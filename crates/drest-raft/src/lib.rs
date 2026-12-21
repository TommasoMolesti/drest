//! Raft consensus for Drest.
//!
//! [`RaftNode`] implements [`Node`]: the nodes elect a leader, the leader
//! puts every client operation in a replicated log, and an operation is
//! applied and answered only once a majority of the nodes has stored it. It
//! follows the extended Raft paper by Ongaro and Ousterhout, "In Search of
//! an Understandable Consensus Algorithm", with client sessions from
//! section 6.3 of Ongaro's thesis, as `docs/milestones/m4-raft-basic.md`
//! specifies:
//!
//! - **Elections.** A follower that hears nothing from a leader for a random
//!   150 to 300 ms becomes a candidate in a new term and asks for votes. A
//!   node votes at most once per term, and only for a candidate whose log is
//!   at least as up to date as its own. A majority makes a leader, which
//!   sends heartbeats every 50 ms and appends an empty entry of its term.
//! - **Replication.** The leader sends entries with the index and term of
//!   the entry before them; a follower whose log does not hold that entry
//!   refuses, and the leader goes back until the logs match. Conflicting
//!   entries of a follower are removed. An entry of the leader's current
//!   term is committed once a majority stores it, with every entry before
//!   it.
//! - **Durability.** Term, vote and log are synced to disk ([`log`]) before
//!   anything that depends on them is sent. The commit index and the state
//!   machine live in memory: after a restart the node learns the commit
//!   index from the leader and applies the committed log from the start.
//! - **Sessions.** The state machine remembers, for each client, the last
//!   operation it applied and its answer. An operation applied before is
//!   not applied again: the node answers with the remembered result.
//! - **Reads** go through the log like writes.

pub mod log;

use std::collections::{BTreeMap, BTreeSet};

use drest_core::{
    Applied, ClientId, Command, Context, Error, Message, Node, NodeId, RequestId, Response, Role,
    Session, StateMachine, TimerId,
};
use drest_storage::{Disk, MemStorage, StorageError};

use crate::log::{DurableState, Entry};

/// Shortest election timeout, in milliseconds.
pub const ELECTION_TIMEOUT_MIN: u64 = 150;
/// Longest election timeout, in milliseconds.
pub const ELECTION_TIMEOUT_MAX: u64 = 300;
/// Time between two heartbeats of a leader, in milliseconds.
pub const HEARTBEAT_INTERVAL: u64 = 50;
/// Most entries a leader sends in one `AppendEntries`.
pub const MAX_ENTRIES_PER_MESSAGE: usize = 64;

/// The messages Raft nodes exchange.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RaftMessage {
    /// A candidate asks for a vote in `term`.
    RequestVote {
        term: u64,
        last_log_index: u64,
        last_log_term: u64,
    },
    /// The answer to a `RequestVote`.
    Vote { term: u64, granted: bool },
    /// The leader of `term` sends `entries`, which follow the entry at
    /// `prev_index`, of term `prev_term`, and its commit index. With no
    /// entries, it is a heartbeat.
    AppendEntries {
        term: u64,
        prev_index: u64,
        prev_term: u64,
        entries: Vec<Entry>,
        commit: u64,
    },
    /// The answer to an `AppendEntries`. On success, `index` is the last
    /// index the follower now holds from the leader; on failure, an index
    /// from which the leader may try again.
    AppendResponse {
        term: u64,
        success: bool,
        index: u64,
    },
}

impl Message for RaftMessage {
    fn name(&self) -> &'static str {
        match self {
            RaftMessage::RequestVote { .. } => "RequestVote",
            RaftMessage::Vote { .. } => "Vote",
            RaftMessage::AppendEntries { .. } => "AppendEntries",
            RaftMessage::AppendResponse { .. } => "AppendResponse",
        }
    }
}

/// A Raft node, with its durable state on a disk of type `D`.
#[derive(Debug)]
pub struct RaftNode<D> {
    state: DurableState<D>,
    role: Role,
    /// The leader of the current term, if this node knows it.
    leader: Option<NodeId>,
    commit_index: u64,
    last_applied: u64,
    machine: StateMachine<MemStorage>,
    /// For each client, its last applied operation and the answer to it.
    sessions: BTreeMap<ClientId, (u64, Result<Response, Error>)>,
    /// While a candidate, the nodes that voted for this node.
    votes: BTreeSet<NodeId>,
    /// While the leader, the next index to send to each other node.
    next_index: BTreeMap<NodeId, u64>,
    /// While the leader, the highest index each other node is known to hold.
    match_index: BTreeMap<NodeId, u64>,
    /// While the leader, the requests waiting for their operation to apply.
    waiting: BTreeMap<Session, Vec<RequestId>>,
    next_timer: TimerId,
    election_timer: Option<TimerId>,
    heartbeat_timer: Option<TimerId>,
}

impl<D: Disk> RaftNode<D> {
    /// Opens a node on `disk`, reading the term, vote and log it holds.
    pub fn open(disk: D) -> Result<Self, StorageError> {
        Ok(Self {
            state: DurableState::open(disk)?,
            role: Role::Follower,
            leader: None,
            commit_index: 0,
            last_applied: 0,
            machine: StateMachine::new(MemStorage::new()),
            sessions: BTreeMap::new(),
            votes: BTreeSet::new(),
            next_index: BTreeMap::new(),
            match_index: BTreeMap::new(),
            waiting: BTreeMap::new(),
            next_timer: 0,
            election_timer: None,
            heartbeat_timer: None,
        })
    }

    /// The node's role.
    pub fn role(&self) -> Role {
        self.role
    }

    /// The node's current term.
    pub fn term(&self) -> u64 {
        self.state.term()
    }

    /// The index of the last entry the node applied.
    pub fn last_applied(&self) -> u64 {
        self.last_applied
    }

    fn majority<C: Context<RaftMessage>>(ctx: &C) -> usize {
        ctx.nodes().len() / 2 + 1
    }

    fn peers<C: Context<RaftMessage>>(ctx: &C) -> Vec<NodeId> {
        let me = ctx.id();
        ctx.nodes().iter().copied().filter(|&n| n != me).collect()
    }

    fn timer<C: Context<RaftMessage>>(&mut self, ctx: &mut C, delay: u64) -> TimerId {
        self.next_timer += 1;
        ctx.set_timer(delay, self.next_timer);
        self.next_timer
    }

    fn reset_election_timer<C: Context<RaftMessage>>(&mut self, ctx: &mut C) {
        let spread = ELECTION_TIMEOUT_MAX - ELECTION_TIMEOUT_MIN + 1;
        let delay = ELECTION_TIMEOUT_MIN + ctx.random() % spread;
        self.election_timer = Some(self.timer(ctx, delay));
    }

    fn set_vote(&mut self, term: u64, voted_for: Option<NodeId>) {
        self.state
            .set_vote(term, voted_for)
            .expect("the Raft state could not be written to disk");
    }

    /// Becomes a follower in `term`, which is at least the current one,
    /// following `leader` if it is known.
    fn become_follower<C: Context<RaftMessage>>(
        &mut self,
        ctx: &mut C,
        term: u64,
        leader: Option<NodeId>,
    ) {
        let new_term = term > self.state.term();
        if new_term {
            self.set_vote(term, None);
        }
        let was = self.role;
        self.role = Role::Follower;
        self.leader = leader;
        self.votes.clear();
        if was != Role::Follower || new_term {
            ctx.role_changed(Role::Follower, term);
        }
        if was == Role::Leader {
            self.heartbeat_timer = None;
            // The operations may still commit under the next leader; the
            // clients retry, and their sessions keep them from applying
            // twice.
            for (_, requests) in std::mem::take(&mut self.waiting) {
                for request in requests {
                    ctx.respond(request, Err(Error::NotLeader { leader }));
                }
            }
            self.reset_election_timer(ctx);
        }
    }

    fn start_election<C: Context<RaftMessage>>(&mut self, ctx: &mut C) {
        let term = self.state.term() + 1;
        let me = ctx.id();
        self.set_vote(term, Some(me));
        self.role = Role::Candidate;
        self.leader = None;
        self.votes = BTreeSet::from([me]);
        ctx.role_changed(Role::Candidate, term);
        self.reset_election_timer(ctx);
        if self.votes.len() >= Self::majority(ctx) {
            self.become_leader(ctx);
            return;
        }
        let request = RaftMessage::RequestVote {
            term,
            last_log_index: self.state.last_index(),
            last_log_term: self.state.last_term(),
        };
        for peer in Self::peers(ctx) {
            ctx.send(peer, request.clone());
        }
    }

    fn become_leader<C: Context<RaftMessage>>(&mut self, ctx: &mut C) {
        let term = self.state.term();
        self.role = Role::Leader;
        self.leader = Some(ctx.id());
        self.votes.clear();
        self.election_timer = None;
        ctx.role_changed(Role::Leader, term);
        let next = self.state.last_index() + 1;
        self.next_index = Self::peers(ctx).into_iter().map(|p| (p, next)).collect();
        self.match_index = Self::peers(ctx).into_iter().map(|p| (p, 0)).collect();
        // An entry of its own term lets the leader commit what earlier
        // leaders left uncommitted.
        self.append(
            ctx,
            Entry {
                term,
                operation: None,
            },
        );
        self.heartbeat(ctx);
    }

    /// Appends `entry` to the leader's log, durably, and sends it.
    fn append<C: Context<RaftMessage>>(&mut self, ctx: &mut C, entry: Entry) {
        self.state
            .replace_from(None, &[entry])
            .expect("the Raft log could not be written to disk");
        for peer in Self::peers(ctx) {
            self.send_entries(ctx, peer);
        }
        self.advance_commit(ctx);
    }

    fn heartbeat<C: Context<RaftMessage>>(&mut self, ctx: &mut C) {
        for peer in Self::peers(ctx) {
            self.send_entries(ctx, peer);
        }
        self.heartbeat_timer = Some(self.timer(ctx, HEARTBEAT_INTERVAL));
    }

    fn send_entries<C: Context<RaftMessage>>(&mut self, ctx: &mut C, peer: NodeId) {
        let next = self.next_index[&peer];
        let prev_index = next - 1;
        let prev_term = self
            .state
            .term_at(prev_index)
            .expect("the leader holds every entry before next_index");
        ctx.send(
            peer,
            RaftMessage::AppendEntries {
                term: self.state.term(),
                prev_index,
                prev_term,
                entries: self.state.entries_from(next, MAX_ENTRIES_PER_MESSAGE),
                commit: self.commit_index,
            },
        );
    }

    /// Commits the highest entry of the current term that a majority holds.
    fn advance_commit<C: Context<RaftMessage>>(&mut self, ctx: &mut C) {
        let term = self.state.term();
        let majority = Self::majority(ctx);
        let mut index = self.state.last_index();
        while index > self.commit_index {
            if self.state.term_at(index) == Some(term) {
                let holders = 1 + self.match_index.values().filter(|&&m| m >= index).count();
                if holders >= majority {
                    self.commit_index = index;
                    break;
                }
            } else {
                break; // Older entries commit only with one of this term.
            }
            index -= 1;
        }
        self.apply_committed(ctx);
    }

    fn apply_committed<C: Context<RaftMessage>>(&mut self, ctx: &mut C) {
        while self.last_applied < self.commit_index {
            self.last_applied += 1;
            let index = self.last_applied;
            let entry = self.state.entry(index).clone();
            let mut effective = false;
            let mut answer = None;
            if let Some((session, command)) = &entry.operation {
                match self.sessions.get(&session.client) {
                    Some((seq, result)) if *seq >= session.seq => {
                        if *seq == session.seq {
                            answer = Some(result.clone());
                        }
                    }
                    _ => {
                        let result = self.machine.apply(command.clone());
                        self.sessions
                            .insert(session.client, (session.seq, result.clone()));
                        effective = true;
                        answer = Some(result);
                    }
                }
            }
            ctx.applied(Applied {
                index,
                term: entry.term,
                operation: entry.operation.clone(),
                effective,
            });
            if let (Some((session, _)), Some(result)) = (&entry.operation, answer) {
                for request in self.waiting.remove(session).unwrap_or_default() {
                    ctx.respond(request, result.clone());
                }
            }
        }
    }

    fn on_request_vote<C: Context<RaftMessage>>(
        &mut self,
        ctx: &mut C,
        from: NodeId,
        term: u64,
        last_log_index: u64,
        last_log_term: u64,
    ) {
        if term > self.state.term() {
            self.become_follower(ctx, term, None);
        }
        let up_to_date =
            (last_log_term, last_log_index) >= (self.state.last_term(), self.state.last_index());
        let free = self.state.voted_for().is_none_or(|v| v == from);
        let granted = term == self.state.term() && free && up_to_date;
        if granted {
            if self.state.voted_for() != Some(from) {
                self.set_vote(term, Some(from));
            }
            self.reset_election_timer(ctx);
        }
        ctx.send(
            from,
            RaftMessage::Vote {
                term: self.state.term(),
                granted,
            },
        );
    }

    fn on_vote<C: Context<RaftMessage>>(
        &mut self,
        ctx: &mut C,
        from: NodeId,
        term: u64,
        granted: bool,
    ) {
        if term > self.state.term() {
            self.become_follower(ctx, term, None);
            return;
        }
        if self.role == Role::Candidate && term == self.state.term() && granted {
            self.votes.insert(from);
            if self.votes.len() >= Self::majority(ctx) {
                self.become_leader(ctx);
            }
        }
    }

    fn on_append_entries<C: Context<RaftMessage>>(
        &mut self,
        ctx: &mut C,
        from: NodeId,
        message: RaftMessage,
    ) {
        let RaftMessage::AppendEntries {
            term,
            prev_index,
            prev_term,
            entries,
            commit,
        } = message
        else {
            unreachable!("on_append_entries gets AppendEntries only");
        };
        let refuse = |node: &Self, ctx: &mut C, index: u64| {
            ctx.send(
                from,
                RaftMessage::AppendResponse {
                    term: node.state.term(),
                    success: false,
                    index,
                },
            );
        };
        if term < self.state.term() {
            refuse(self, ctx, 0);
            return;
        }
        if term > self.state.term() || self.role != Role::Follower {
            self.become_follower(ctx, term, Some(from));
        } else {
            self.leader = Some(from);
        }
        self.reset_election_timer(ctx);

        if prev_index > self.state.last_index() {
            refuse(self, ctx, self.state.last_index());
            return;
        }
        if self.state.term_at(prev_index) != Some(prev_term) {
            refuse(self, ctx, prev_index - 1);
            return;
        }
        // Skip the entries already held; remove what conflicts.
        let mut truncate = None;
        let mut first_new = entries.len();
        for (offset, entry) in entries.iter().enumerate() {
            let index = prev_index + 1 + offset as u64;
            match self.state.term_at(index) {
                Some(held) if held == entry.term => {}
                Some(_) => {
                    truncate = Some(index);
                    first_new = offset;
                    break;
                }
                None => {
                    first_new = offset;
                    break;
                }
            }
        }
        self.state
            .replace_from(truncate, &entries[first_new..])
            .expect("the Raft log could not be written to disk");

        let last_new = prev_index + entries.len() as u64;
        if commit > self.commit_index {
            self.commit_index = self.commit_index.max(commit.min(last_new));
        }
        self.apply_committed(ctx);
        ctx.send(
            from,
            RaftMessage::AppendResponse {
                term: self.state.term(),
                success: true,
                index: last_new,
            },
        );
    }

    fn on_append_response<C: Context<RaftMessage>>(
        &mut self,
        ctx: &mut C,
        from: NodeId,
        term: u64,
        success: bool,
        index: u64,
    ) {
        if term > self.state.term() {
            self.become_follower(ctx, term, None);
            return;
        }
        if self.role != Role::Leader || term != self.state.term() {
            return;
        }
        let matched = self.match_index[&from];
        if success {
            let matched = matched.max(index);
            self.match_index.insert(from, matched);
            let next = self.next_index[&from].max(matched + 1);
            self.next_index.insert(from, next);
            self.advance_commit(ctx);
            if next <= self.state.last_index() {
                self.send_entries(ctx, from);
            }
        } else {
            let next = self.next_index[&from].saturating_sub(1).min(index + 1);
            self.next_index.insert(from, next.max(matched + 1).max(1));
            self.send_entries(ctx, from);
        }
    }
}

impl<D: Disk> Node for RaftNode<D> {
    type Message = RaftMessage;

    fn on_start<C: Context<RaftMessage>>(&mut self, ctx: &mut C) {
        ctx.role_changed(Role::Follower, self.state.term());
        self.reset_election_timer(ctx);
    }

    fn on_message<C: Context<RaftMessage>>(
        &mut self,
        ctx: &mut C,
        from: NodeId,
        message: RaftMessage,
    ) {
        match message {
            RaftMessage::RequestVote {
                term,
                last_log_index,
                last_log_term,
            } => self.on_request_vote(ctx, from, term, last_log_index, last_log_term),
            RaftMessage::Vote { term, granted } => self.on_vote(ctx, from, term, granted),
            RaftMessage::AppendEntries { .. } => self.on_append_entries(ctx, from, message),
            RaftMessage::AppendResponse {
                term,
                success,
                index,
            } => self.on_append_response(ctx, from, term, success, index),
        }
    }

    fn on_timer<C: Context<RaftMessage>>(&mut self, ctx: &mut C, timer: TimerId) {
        if Some(timer) == self.election_timer && self.role != Role::Leader {
            self.start_election(ctx);
        } else if Some(timer) == self.heartbeat_timer && self.role == Role::Leader {
            self.heartbeat(ctx);
        }
    }

    fn on_request<C: Context<RaftMessage>>(
        &mut self,
        ctx: &mut C,
        request: RequestId,
        session: Session,
        command: Command,
    ) {
        if self.role != Role::Leader {
            ctx.respond(
                request,
                Err(Error::NotLeader {
                    leader: self.leader,
                }),
            );
            return;
        }
        if let Some((seq, result)) = self.sessions.get(&session.client)
            && *seq >= session.seq
        {
            // Applied already. An older operation has no client waiting
            // for it any more, so it gets no answer.
            if *seq == session.seq {
                ctx.respond(request, result.clone());
            }
            return;
        }
        if let Some(requests) = self.waiting.get_mut(&session) {
            requests.push(request);
            return;
        }
        self.waiting.insert(session, vec![request]);
        let term = self.state.term();
        self.append(
            ctx,
            Entry {
                term,
                operation: Some((session, command)),
            },
        );
    }
}

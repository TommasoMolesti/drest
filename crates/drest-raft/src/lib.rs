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
//!   machine live in memory: after a restart the node starts from its
//!   snapshot, learns the commit index from the leader and applies the
//!   committed log after the snapshot.
//! - **Snapshots.** After applying every hundredth entry a node saves its
//!   state machine and sessions and cuts its log there; a follower that
//!   needs entries the leader has cut gets the leader's snapshot.
//! - **Sessions.** The state machine remembers, for each client, the last
//!   operation it applied and its answer. An operation applied before is
//!   not applied again: the node answers with the remembered result.
//! - **Reads** skip the log (ReadIndex, section 6.4 of the thesis). Once
//!   the leader has committed an entry of its own term, it notes its commit
//!   index as the read's index and sends a round of
//!   [`ReadHeartbeat`](RaftMessage::ReadHeartbeat)s, numbered after every
//!   read already waiting. When a majority, counting itself, has answered
//!   that round in its term, no other leader can have been elected when the
//!   read arrived; it answers from its state machine once it has applied
//!   up to the read's index.

pub mod log;

use std::collections::{BTreeMap, BTreeSet};

use drest_core::{
    Applied, ClientId, Command, Context, Error, Message, Node, NodeId, RequestId, Response, Role,
    Session, SnapshotKind, StateMachine, TimerId,
};
use drest_storage::{Disk, MemStorage, Storage, StorageError};

use crate::log::{DurableState, Entry, SavedResult, Snapshot};

/// Shortest election timeout, in milliseconds.
pub const ELECTION_TIMEOUT_MIN: u64 = 150;
/// Longest election timeout, in milliseconds.
pub const ELECTION_TIMEOUT_MAX: u64 = 300;
/// Time between two heartbeats of a leader, in milliseconds.
pub const HEARTBEAT_INTERVAL: u64 = 50;
/// Most entries a leader sends in one `AppendEntries`.
pub const MAX_ENTRIES_PER_MESSAGE: usize = 64;
/// A node takes a snapshot after applying an entry whose index is a
/// multiple of this.
pub const SNAPSHOT_INTERVAL: u64 = 100;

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
    /// The leader of `term` sends its snapshot, whole, to a follower that
    /// needs entries the leader has cut from its log. The follower answers
    /// with an `AppendResponse`.
    InstallSnapshot { term: u64, snapshot: Snapshot },
    /// The leader of `term` asks whether it is still the leader, in its
    /// latest round of read confirmations, `round`; an answer confirms the
    /// reads waiting for that round or an earlier one. A follower treats it
    /// as a heartbeat.
    ReadHeartbeat { term: u64, round: u64 },
    /// The answer to a `ReadHeartbeat`, in the follower's current `term`.
    /// `round` is the heartbeat's round if the follower accepted the
    /// sender as leader of `term`, and 0, which confirms nothing, if the
    /// heartbeat came from an older term.
    ReadHeartbeatResponse { term: u64, round: u64 },
}

impl Message for RaftMessage {
    fn name(&self) -> &'static str {
        match self {
            RaftMessage::RequestVote { .. } => "RequestVote",
            RaftMessage::Vote { .. } => "Vote",
            RaftMessage::AppendEntries { .. } => "AppendEntries",
            RaftMessage::AppendResponse { .. } => "AppendResponse",
            RaftMessage::InstallSnapshot { .. } => "InstallSnapshot",
            RaftMessage::ReadHeartbeat { .. } => "ReadHeartbeat",
            RaftMessage::ReadHeartbeatResponse { .. } => "ReadHeartbeatResponse",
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
    /// While the leader, the reads waiting for their round of heartbeats
    /// or for the state machine to catch up, oldest first.
    reads: Vec<Read>,
    /// The number of the latest round of read heartbeats this node sent.
    round: u64,
    /// While the leader, the latest round each other node answered in the
    /// current term.
    round_acked: BTreeMap<NodeId, u64>,
    /// Wrong on purpose, for tests only: answer reads at once from the
    /// state machine, without ReadIndex.
    unsafe_reads: bool,
}

/// A read waiting at the leader.
#[derive(Debug)]
struct Read {
    request: RequestId,
    command: Command,
    /// The round of heartbeats that must confirm the leader, and the index
    /// the state machine must reach; `None` until the leader has committed
    /// an entry of its term.
    ready: Option<(u64, u64)>,
}

impl<D: Disk> RaftNode<D> {
    /// Opens a node on `disk`, reading the term, vote, log and snapshot it
    /// holds. With a snapshot, the state machine starts from it.
    pub fn open(disk: D) -> Result<Self, StorageError> {
        let state = DurableState::open(disk)?;
        let (machine, sessions) = match state.snapshot() {
            Some(snapshot) => restore(snapshot),
            None => (StateMachine::new(MemStorage::new()), BTreeMap::new()),
        };
        let applied = state.snapshot_index();
        Ok(Self {
            state,
            role: Role::Follower,
            leader: None,
            commit_index: applied,
            last_applied: applied,
            machine,
            sessions,
            votes: BTreeSet::new(),
            next_index: BTreeMap::new(),
            match_index: BTreeMap::new(),
            waiting: BTreeMap::new(),
            next_timer: 0,
            election_timer: None,
            heartbeat_timer: None,
            reads: Vec::new(),
            round: 0,
            round_acked: BTreeMap::new(),
            unsafe_reads: false,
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

    /// For tests only, and wrong on purpose: the leader answers reads at
    /// once from its state machine, without checking that it is still the
    /// leader. A leader cut off from the others then serves old values.
    #[doc(hidden)]
    pub fn with_unsafe_reads(mut self) -> Self {
        self.unsafe_reads = true;
        self
    }

    /// The index of the last entry its snapshot covers, or 0.
    pub fn snapshot_index(&self) -> u64 {
        self.state.snapshot_index()
    }

    /// How many entries the node's log holds after its snapshot.
    pub fn log_len(&self) -> usize {
        self.state.log_len()
    }

    /// Saves a snapshot of the state machine as of the last applied entry.
    fn take_snapshot<C: Context<RaftMessage>>(&mut self, ctx: &mut C, term: u64) {
        let snapshot = Snapshot {
            index: self.last_applied,
            term,
            data: self
                .machine
                .storage()
                .iter()
                .map(|(k, v)| (k.to_vec(), v.to_vec()))
                .collect(),
            sessions: self
                .sessions
                .iter()
                .map(|(&client, (seq, result))| (client, *seq, SavedResult::save(result)))
                .collect(),
        };
        self.state
            .save_snapshot(snapshot)
            .expect("the snapshot could not be written to disk");
        ctx.snapshot(drest_core::Snapshot {
            kind: SnapshotKind::Taken,
            index: self.last_applied,
            term,
        });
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
            for read in std::mem::take(&mut self.reads) {
                ctx.respond(read.request, Err(Error::NotLeader { leader }));
            }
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
        self.round_acked = Self::peers(ctx).into_iter().map(|p| (p, 0)).collect();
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
        // The latest round may have been lost: send it again while reads
        // wait for it. Its answers are sent after every waiting read
        // arrived, so they confirm them as well as the first ones would.
        if self.reads.iter().any(|read| read.ready.is_some()) {
            let message = RaftMessage::ReadHeartbeat {
                term: self.state.term(),
                round: self.round,
            };
            for peer in Self::peers(ctx) {
                ctx.send(peer, message.clone());
            }
        }
        self.heartbeat_timer = Some(self.timer(ctx, HEARTBEAT_INTERVAL));
    }

    fn send_entries<C: Context<RaftMessage>>(&mut self, ctx: &mut C, peer: NodeId) {
        let next = self.next_index[&peer];
        if next <= self.state.snapshot_index() {
            let snapshot = self
                .state
                .snapshot()
                .expect("a log that starts late has a snapshot")
                .clone();
            ctx.send(
                peer,
                RaftMessage::InstallSnapshot {
                    term: self.state.term(),
                    snapshot,
                },
            );
            return;
        }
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
        self.start_read_round(ctx);
    }

    /// Whether the leader has committed an entry of its current term, so
    /// that its commit index is at least that of any earlier leader.
    fn committed_in_term(&self) -> bool {
        self.state.term_at(self.commit_index) == Some(self.state.term())
    }

    /// Gives the reads that have no round yet the next one, and sends it.
    fn start_read_round<C: Context<RaftMessage>>(&mut self, ctx: &mut C) {
        if self.role != Role::Leader
            || !self.committed_in_term()
            || self.reads.iter().all(|read| read.ready.is_some())
        {
            return;
        }
        self.round += 1;
        let ready = Some((self.round, self.commit_index));
        for read in self.reads.iter_mut().filter(|read| read.ready.is_none()) {
            read.ready = ready;
        }
        let message = RaftMessage::ReadHeartbeat {
            term: self.state.term(),
            round: self.round,
        };
        for peer in Self::peers(ctx) {
            ctx.send(peer, message.clone());
        }
        self.serve_reads(ctx);
    }

    /// Answers the reads whose round a majority confirmed and whose index
    /// the state machine has reached, in order.
    fn serve_reads<C: Context<RaftMessage>>(&mut self, ctx: &mut C) {
        if self.role != Role::Leader {
            return;
        }
        let majority = Self::majority(ctx);
        let mut acked: Vec<u64> = self.round_acked.values().copied().collect();
        acked.sort_unstable_by(|a, b| b.cmp(a));
        // The highest round that this node and enough others answered.
        let confirmed = if majority <= 1 {
            self.round
        } else {
            acked.get(majority - 2).copied().unwrap_or(0)
        };
        // A node applies every entry as soon as it learns it is committed,
        // so a leader has always applied up to its commit index; the wait
        // costs nothing, and keeps reads right if applying ever lags.
        let applied = self.last_applied;
        let (now, later): (Vec<Read>, Vec<Read>) = std::mem::take(&mut self.reads)
            .into_iter()
            .partition(|read| {
                read.ready
                    .is_some_and(|(round, index)| round <= confirmed && index <= applied)
            });
        self.reads = later;
        for read in now {
            let result = self.machine.apply(read.command);
            ctx.respond(read.request, result);
        }
    }

    fn on_read_heartbeat<C: Context<RaftMessage>>(
        &mut self,
        ctx: &mut C,
        from: NodeId,
        term: u64,
        round: u64,
    ) {
        // Round numbers start again from 0 when a node restarts, so an
        // answer to a heartbeat of an older term must not carry its round:
        // the sender may have restarted and lead this term, with rounds of
        // the same numbers that this answer did not see.
        let mut answered = 0;
        if term >= self.state.term() {
            if term > self.state.term() || self.role != Role::Follower {
                self.become_follower(ctx, term, Some(from));
            } else {
                self.leader = Some(from);
            }
            self.reset_election_timer(ctx);
            answered = round;
        }
        ctx.send(
            from,
            RaftMessage::ReadHeartbeatResponse {
                term: self.state.term(),
                round: answered,
            },
        );
    }

    fn on_read_heartbeat_response<C: Context<RaftMessage>>(
        &mut self,
        ctx: &mut C,
        from: NodeId,
        term: u64,
        round: u64,
    ) {
        if term > self.state.term() {
            self.become_follower(ctx, term, None);
            return;
        }
        if self.role != Role::Leader || term != self.state.term() {
            return;
        }
        let acked = self.round_acked.entry(from).or_insert(0);
        *acked = (*acked).max(round);
        self.serve_reads(ctx);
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
            if index.is_multiple_of(SNAPSHOT_INTERVAL) {
                self.take_snapshot(ctx, entry.term);
            }
        }
        self.serve_reads(ctx);
    }

    fn on_install_snapshot<C: Context<RaftMessage>>(
        &mut self,
        ctx: &mut C,
        from: NodeId,
        term: u64,
        snapshot: Snapshot,
    ) {
        if term < self.state.term() {
            ctx.send(
                from,
                RaftMessage::AppendResponse {
                    term: self.state.term(),
                    success: false,
                    index: 0,
                },
            );
            return;
        }
        if term > self.state.term() || self.role != Role::Follower {
            self.become_follower(ctx, term, Some(from));
        } else {
            self.leader = Some(from);
        }
        self.reset_election_timer(ctx);
        let index = snapshot.index;
        // A snapshot no newer than what this node applied adds nothing.
        if index > self.last_applied {
            let (machine, sessions) = restore(&snapshot);
            let snapshot_term = snapshot.term;
            self.state
                .save_snapshot(snapshot)
                .expect("the snapshot could not be written to disk");
            self.machine = machine;
            self.sessions = sessions;
            self.last_applied = index;
            self.commit_index = self.commit_index.max(index);
            ctx.snapshot(drest_core::Snapshot {
                kind: SnapshotKind::Installed,
                index,
                term: snapshot_term,
            });
        }
        ctx.send(
            from,
            RaftMessage::AppendResponse {
                term: self.state.term(),
                success: true,
                index,
            },
        );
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
            mut prev_index,
            mut prev_term,
            mut entries,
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

        // Entries up to the snapshot are committed and already here.
        let last_sent = prev_index + entries.len() as u64;
        let base = self.state.snapshot_index();
        if prev_index < base {
            let covered = ((base - prev_index) as usize).min(entries.len());
            entries.drain(..covered);
            if last_sent <= base {
                ctx.send(
                    from,
                    RaftMessage::AppendResponse {
                        term: self.state.term(),
                        success: true,
                        index: last_sent,
                    },
                );
                return;
            }
            prev_index = base;
            prev_term = self.state.term_at(base).expect("the snapshot's term");
        }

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
        if let Some(snapshot) = self.state.snapshot() {
            ctx.snapshot(drest_core::Snapshot {
                kind: SnapshotKind::Loaded,
                index: snapshot.index,
                term: snapshot.term,
            });
        }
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
            RaftMessage::InstallSnapshot { term, snapshot } => {
                self.on_install_snapshot(ctx, from, term, snapshot)
            }
            RaftMessage::ReadHeartbeat { term, round } => {
                self.on_read_heartbeat(ctx, from, term, round)
            }
            RaftMessage::ReadHeartbeatResponse { term, round } => {
                self.on_read_heartbeat_response(ctx, from, term, round)
            }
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
        if let Command::Get { .. } = command {
            if let Err(error) = command.validate() {
                // An invalid read reads nothing: no need to wait.
                ctx.respond(request, Err(error));
                return;
            }
            if self.unsafe_reads {
                let result = self.machine.apply(command);
                ctx.respond(request, result);
                return;
            }
            self.reads.push(Read {
                request,
                command,
                ready: None,
            });
            self.start_read_round(ctx);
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

/// The state machine and sessions a snapshot holds.
type Restored = (
    StateMachine<MemStorage>,
    BTreeMap<ClientId, (u64, Result<Response, Error>)>,
);

fn restore(snapshot: &Snapshot) -> Restored {
    let mut storage = MemStorage::new();
    for (key, value) in &snapshot.data {
        storage
            .put(key.clone(), value.clone())
            .expect("memory storage never fails");
    }
    let sessions = snapshot
        .sessions
        .iter()
        .map(|(client, seq, result)| (*client, (*seq, result.restore())))
        .collect();
    (StateMachine::new(storage), sessions)
}

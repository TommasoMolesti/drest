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
//! - **Members** change one node at a time, as
//!   `docs/milestones/m5b-membership-changes.md` specifies (chapter 4 of the
//!   thesis). A [`Configuration`] travels in the log, and a node uses the
//!   latest one in its log from the moment it holds it, committed or not. A
//!   new node is first a learner, which gets the log but does not count, and
//!   becomes a voter once it has caught up. The leader refuses a change
//!   while another is not committed, and until it has committed an entry of
//!   its own term. A leader that removes itself leads until that entry
//!   commits, without counting itself, and then steps down. A node that
//!   heard from its leader less than the shortest election timeout ago
//!   ignores requests for votes, so that a removed node that does not know
//!   it was removed cannot depose the leader. The id of a removed node is
//!   never used again: whoever comes back does so as a new node.

pub mod log;

use std::collections::{BTreeMap, BTreeSet};

use drest_core::{
    Applied, ClientId, Command, Configuration, ConfigurationEvent, Context, Error,
    MembershipChange, Message, Node, NodeId, RequestId, Response, Role, Session, SnapshotKind,
    StateMachine, TimerId,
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
/// Fewest voters a change of members may leave.
pub const MIN_VOTERS: usize = 3;
/// Most voters a change of members may leave.
pub const MAX_VOTERS: usize = 5;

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
    /// When this node last heard from the leader of the current term, if it
    /// did since it started.
    heard: Option<u64>,
    /// While the leader, the index each learner must hold to become a voter.
    catch_up: BTreeMap<NodeId, u64>,
    /// While the leader, the changes of members not answered yet.
    changes: Vec<(RequestId, MembershipChange)>,
    /// While the leader, the next index to send to each other member.
    next_index: BTreeMap<NodeId, u64>,
    /// While the leader, the highest index each other member is known to hold.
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
    /// Opens one of the nodes a cluster starts with. On a new disk it first
    /// writes `voters` as the cluster's members; on a disk already in use it
    /// does what [`RaftNode::open`] does.
    ///
    /// Never use it for a node that joins a running cluster, or that comes
    /// back with an empty disk: it would vote as if it had been there.
    pub fn bootstrap(
        disk: D,
        voters: impl IntoIterator<Item = NodeId>,
    ) -> Result<Self, StorageError> {
        let mut node = Self::open(disk)?;
        node.state.initialize(Configuration::of_voters(voters))?;
        Ok(node)
    }

    /// Opens a node on `disk`, reading the term, vote, log, members and
    /// snapshot it holds. With a snapshot, the state machine starts from it.
    ///
    /// On a new disk the node knows no members: it waits, without ever
    /// starting an election, until the leader of the cluster it joins sends
    /// it the log.
    ///
    /// Never open an empty disk under the id of a node that was ever a
    /// member: members that missed its removal would trust its answers.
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
            heard: None,
            catch_up: BTreeMap::new(),
            changes: Vec::new(),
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

    /// The members of the cluster, as far as this node knows: the latest
    /// configuration in its log, committed or not.
    pub fn configuration(&self) -> &Configuration {
        self.state.configuration()
    }

    /// How many entries the node's log holds after its snapshot.
    pub fn log_len(&self) -> usize {
        self.state.log_len()
    }

    /// Saves a snapshot of the state machine as of the last applied entry.
    ///
    /// Does nothing if the node does not know the members as of that entry:
    /// one that joined and has not applied a configuration yet. It takes the
    /// next snapshot instead.
    fn take_snapshot<C: Context<RaftMessage>>(&mut self, ctx: &mut C, term: u64) {
        let configuration = self.state.configuration_at(self.last_applied).clone();
        if configuration == Configuration::default() {
            return;
        }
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
            configuration,
        };
        self.state
            .save_snapshot(snapshot)
            .expect("the snapshot could not be written to disk");
        ctx.snapshot(drest_core::Snapshot {
            kind: SnapshotKind::Taken,
            index: self.last_applied,
            term,
        });
        self.report_saved(ctx);
    }

    /// Reports the configuration in the snapshot just saved.
    fn report_saved<C: Context<RaftMessage>>(&self, ctx: &mut C) {
        let saved = self.state.snapshot().expect("a snapshot was just saved");
        ctx.configuration(ConfigurationEvent::Saved, saved.index, &saved.configuration);
    }

    /// The highest value that a majority of the voters has reached. `mine`
    /// is this node's own, used only if it is a voter; a voter missing from
    /// `others` has reached 0.
    fn majority_reached(&self, me: NodeId, mine: u64, others: &BTreeMap<NodeId, u64>) -> u64 {
        let mut reached: Vec<u64> = self
            .configuration()
            .voters
            .iter()
            .map(|voter| {
                if *voter == me {
                    mine
                } else {
                    others.get(voter).copied().unwrap_or(0)
                }
            })
            .collect();
        reached.sort_unstable_by(|a, b| b.cmp(a));
        // With n voters a majority is n / 2 + 1 of them.
        reached.get(reached.len() / 2).copied().unwrap_or(0)
    }

    /// Whether a majority of the voters voted for this node.
    fn elected(&self) -> bool {
        let voters = &self.configuration().voters;
        self.votes.intersection(voters).count() > voters.len() / 2
    }

    /// The other voters.
    fn other_voters(&self, me: NodeId) -> Vec<NodeId> {
        let voters = &self.configuration().voters;
        voters.iter().copied().filter(|&n| n != me).collect()
    }

    /// The other members, which get the log: voters and learners.
    fn peers(&self, me: NodeId) -> Vec<NodeId> {
        let Configuration {
            voters, learners, ..
        } = self.configuration();
        voters
            .union(learners)
            .copied()
            .filter(|&n| n != me)
            .collect()
    }

    /// Whether this node may start an election: it is a voter, or its
    /// removal is not known to be committed. In that case the others may
    /// still need it, as the only one with an up-to-date log (section 4.2.2
    /// of the thesis).
    fn may_campaign(&self, me: NodeId) -> bool {
        self.state
            .configurations_from(self.commit_index)
            .any(|configuration| configuration.voters.contains(&me))
    }

    /// Whether the configuration in use is not committed, as far as this
    /// node knows.
    fn configuration_pending(&self) -> bool {
        self.state.configuration_index() > self.commit_index
    }

    /// Takes `from` as the leader of the current term.
    fn heard_from_leader<C: Context<RaftMessage>>(&mut self, ctx: &mut C, from: NodeId) {
        self.leader = Some(from);
        self.heard = Some(ctx.now());
        self.reset_election_timer(ctx);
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
        self.heard = None;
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
            for (request, _) in std::mem::take(&mut self.changes) {
                ctx.respond(request, Err(Error::NotLeader { leader }));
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
        self.heard = None;
        self.votes = BTreeSet::from([me]);
        ctx.role_changed(Role::Candidate, term);
        self.reset_election_timer(ctx);
        if self.elected() {
            self.become_leader(ctx);
            return;
        }
        let request = RaftMessage::RequestVote {
            term,
            last_log_index: self.state.last_index(),
            last_log_term: self.state.last_term(),
        };
        for peer in self.other_voters(me) {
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
        let peers = self.peers(ctx.id());
        self.next_index = peers.iter().map(|&p| (p, next)).collect();
        self.match_index = peers.iter().map(|&p| (p, 0)).collect();
        self.round_acked = peers.iter().map(|&p| (p, 0)).collect();
        // This leader finishes adding the learners an earlier one left. What
        // was committed when they were added comes before the entry that made
        // them learners.
        let index = self.state.configuration_index();
        let learners = self.configuration().learners.iter();
        self.catch_up = learners.map(|&learner| (learner, index)).collect();
        // An entry of its own term lets the leader commit what earlier
        // leaders left uncommitted.
        self.append(ctx, Entry::empty(term));
        self.heartbeat(ctx);
    }

    /// Appends `entry` to the leader's log, durably, and sends it.
    fn append<C: Context<RaftMessage>>(&mut self, ctx: &mut C, entry: Entry) {
        self.write_entries(ctx, None, &[entry]);
        for peer in self.peers(ctx.id()) {
            self.send_entries(ctx, peer);
        }
        self.advance_commit(ctx);
    }

    /// Removes the entries from `truncate` on, if given, adds `entries`, and
    /// reports the configurations this node uses because of it.
    fn write_entries<C: Context<RaftMessage>>(
        &mut self,
        ctx: &mut C,
        truncate: Option<u64>,
        entries: &[Entry],
    ) {
        let used = self.state.configuration_index();
        self.state
            .replace_from(truncate, entries)
            .expect("the Raft log could not be written to disk");
        if let Some(from) = truncate
            && used >= from
        {
            let (index, configuration) = self.state.configuration_entry_at(from - 1);
            ctx.configuration(ConfigurationEvent::Reverted, index, configuration);
        }
        let first = self.state.last_index() + 1 - entries.len() as u64;
        for (index, entry) in (first..).zip(entries) {
            if let Some(configuration) = &entry.configuration {
                ctx.configuration(ConfigurationEvent::Adopted, index, configuration);
            }
        }
    }

    /// Appends an entry that makes `configuration` the cluster's, and
    /// starts using it.
    fn change_configuration<C: Context<RaftMessage>>(
        &mut self,
        ctx: &mut C,
        configuration: Configuration,
    ) {
        // Forget the nodes that leave: they never come back.
        self.next_index.retain(|n, _| configuration.contains(*n));
        self.match_index.retain(|n, _| configuration.contains(*n));
        self.round_acked.retain(|n, _| configuration.contains(*n));
        self.catch_up
            .retain(|n, _| configuration.learners.contains(n));
        let me = ctx.id();
        let next = self.state.last_index() + 1;
        for &member in configuration.voters.union(&configuration.learners) {
            if member != me {
                self.next_index.entry(member).or_insert(next);
                self.match_index.entry(member).or_insert(0);
                self.round_acked.entry(member).or_insert(0);
            }
        }
        let term = self.state.term();
        self.append(ctx, Entry::configuration(term, configuration));
    }

    /// Makes a voter of the first learner that has caught up, if the
    /// configuration can change now.
    fn promote_learner<C: Context<RaftMessage>>(&mut self, ctx: &mut C) {
        if self.role != Role::Leader || self.configuration_pending() || !self.committed_in_term() {
            return;
        }
        let ready = self
            .catch_up
            .iter()
            .find(|(learner, index)| self.match_index.get(learner) >= Some(index))
            .map(|(&learner, _)| learner);
        if let Some(learner) = ready {
            let mut configuration = self.configuration().clone();
            configuration.learners.remove(&learner);
            configuration.voters.insert(learner);
            self.change_configuration(ctx, configuration);
        }
    }

    /// Answers the changes of members that `configuration`, now committed,
    /// completes or makes impossible.
    fn answer_changes<C: Context<RaftMessage>>(
        &mut self,
        ctx: &mut C,
        configuration: &Configuration,
    ) {
        self.changes.retain(|&(request, change)| {
            let answer = match change {
                MembershipChange::Add(node) if configuration.voters.contains(&node) => {
                    Ok(Response::Ok)
                }
                // Removed again before it became a voter.
                MembershipChange::Add(node) if !configuration.contains(node) => {
                    Err(Error::ChangeRefused)
                }
                MembershipChange::Remove(node) if !configuration.contains(node) => Ok(Response::Ok),
                _ => return true,
            };
            ctx.respond(request, answer);
            false
        });
    }

    fn heartbeat<C: Context<RaftMessage>>(&mut self, ctx: &mut C) {
        for peer in self.peers(ctx.id()) {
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
            for peer in self.other_voters(ctx.id()) {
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
        let held = self.majority_reached(ctx.id(), self.state.last_index(), &self.match_index);
        // Terms never go down along the log, so if the entry at `held` is of
        // an older term, no entry before it is of this one. Older entries
        // commit only with one of this term.
        if held > self.commit_index && self.state.term_at(held) == Some(self.state.term()) {
            self.commit_index = held;
        }
        self.apply_committed(ctx);
        self.start_read_round(ctx);
        self.promote_learner(ctx);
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
        for peer in self.other_voters(ctx.id()) {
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
        let confirmed = self.majority_reached(ctx.id(), self.round, &self.round_acked);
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
            }
            self.heard_from_leader(ctx, from);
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
        let Some(acked) = self.round_acked.get_mut(&from) else {
            return; // Not a member any more.
        };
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
            if let Some(configuration) = &entry.configuration {
                ctx.configuration(ConfigurationEvent::Committed, index, configuration);
                self.answer_changes(ctx, configuration);
            }
            if index.is_multiple_of(SNAPSHOT_INTERVAL) {
                self.take_snapshot(ctx, entry.term);
            }
        }
        if self.role == Role::Leader
            && !self.configuration_pending()
            && !self.configuration().contains(ctx.id())
        {
            // The leader's own removal is committed: its work is done.
            self.become_follower(ctx, self.state.term(), None);
            return;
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
        }
        self.heard_from_leader(ctx, from);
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
            self.report_saved(ctx);
            // If the log goes on after the snapshot with a later
            // configuration, the node still uses that one.
            if self.state.configuration_index() == index {
                ctx.configuration(ConfigurationEvent::Installed, index, self.configuration());
            }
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
        // The cluster has a working leader: do not let a node that does not
        // hear from it, such as a removed one, depose it. A leader hears from
        // itself; if it was replaced, the answers to its own messages say so.
        // The node asking may be a voter in a configuration this one does
        // not have yet, so who it is does not matter.
        let hears_a_leader = self.role == Role::Leader
            || self
                .heard
                .is_some_and(|at| ctx.now().saturating_sub(at) < ELECTION_TIMEOUT_MIN);
        if hears_a_leader {
            return;
        }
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
            if self.elected() {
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
        }
        self.heard_from_leader(ctx, from);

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
        self.write_entries(ctx, truncate, &entries[first_new..]);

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
        let Some(&matched) = self.match_index.get(&from) else {
            return; // Not a member any more.
        };
        if success {
            let matched = matched.max(index);
            self.match_index.insert(from, matched);
            let next = self.next_index[&from].max(matched + 1);
            self.next_index.insert(from, next);
            self.advance_commit(ctx);
            // Committing may have ended this node's lead, or sent the rest.
            if self.role == Role::Leader && next <= self.state.last_index() {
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
        ctx.configuration(
            ConfigurationEvent::Started,
            self.state.configuration_index(),
            self.configuration(),
        );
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
            // Otherwise wait: hearing from a leader sets the timer again.
            if self.may_campaign(ctx.id()) {
                self.start_election(ctx);
            }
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
        self.append(ctx, Entry::operation(term, session, command));
    }

    fn on_membership_change<C: Context<RaftMessage>>(
        &mut self,
        ctx: &mut C,
        request: RequestId,
        change: MembershipChange,
    ) {
        if self.role != Role::Leader {
            let leader = self.leader;
            ctx.respond(request, Err(Error::NotLeader { leader }));
            return;
        }
        // Until it has committed an entry of its term, a leader may not know
        // of a change an earlier leader committed, and two changes made side
        // by side may have majorities with no node in common (Ongaro's
        // correction of 2015).
        if self.configuration_pending() || !self.committed_in_term() {
            ctx.respond(request, Err(Error::Busy));
            return;
        }
        let mut next = self.configuration().clone();
        let allowed = match change {
            MembershipChange::Add(node) => {
                // A node that comes back has forgotten its votes and its log,
                // but a member that missed its removal would still count it.
                // With a new id, nobody takes it for the old one.
                let new = node > next.highest_id;
                next.highest_id = node;
                next.learners.insert(node);
                // Every learner is going to be a voter.
                let voters = next.voters.len() + next.learners.len();
                new && (MIN_VOTERS..=MAX_VOTERS).contains(&voters)
            }
            MembershipChange::Remove(node) => {
                next.learners.remove(&node)
                    || (next.voters.remove(&node)
                        && (MIN_VOTERS..=MAX_VOTERS).contains(&next.voters.len()))
            }
        };
        if !allowed {
            ctx.respond(request, Err(Error::ChangeRefused));
            return;
        }
        self.changes.push((request, change));
        if let MembershipChange::Add(node) = change {
            self.catch_up.insert(node, self.commit_index);
        }
        self.change_configuration(ctx, next);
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

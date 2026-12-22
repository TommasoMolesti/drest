//! The interface between protocol code and the world around it.
//!
//! A [`Node`] never does I/O, reads a clock or spawns work by itself: it
//! reacts to events and acts through a [`Context`]. The deterministic
//! simulator provides one context; a real network runtime can provide
//! another without changing protocol code.

use std::collections::BTreeSet;
use std::fmt::Debug;

use serde::{Deserialize, Serialize};

use crate::{Command, Error, Response};

/// Identifies a node in the cluster. Ids start at 1.
pub type NodeId = u64;

/// Identifies one client request, as the node receives it.
pub type RequestId = u64;

/// Identifies a timer, chosen by the node that sets it.
pub type TimerId = u64;

/// Identifies a client. Ids start at 1.
pub type ClientId = u64;

/// Which operation of which client a request carries.
///
/// A client numbers its operations 1, 2, 3, … and sends every retry of an
/// operation, to the same node or to another one, with the same number. A
/// protocol uses this to apply each operation at most once, however many
/// times it arrives (client sessions, section 6.3 of Ongaro's thesis).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Session {
    /// The client that sent the request.
    pub client: ClientId,
    /// The operation's number among that client's operations.
    pub seq: u64,
}

/// The members of a cluster.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Configuration {
    /// The nodes that vote and count for majorities.
    pub voters: BTreeSet<NodeId>,
    /// The nodes that receive the log but neither vote nor count, while
    /// they catch up.
    pub learners: BTreeSet<NodeId>,
    /// The highest id a member ever had, here or in an earlier
    /// configuration. A node that is added needs a higher one.
    pub highest_id: NodeId,
}

impl Configuration {
    /// A configuration of `voters`, with no learners.
    pub fn of_voters(voters: impl IntoIterator<Item = NodeId>) -> Self {
        let voters: BTreeSet<NodeId> = voters.into_iter().collect();
        Self {
            highest_id: voters.last().copied().unwrap_or(0),
            voters,
            learners: BTreeSet::new(),
        }
    }

    /// Whether `node` is a voter or a learner.
    pub fn contains(&self, node: NodeId) -> bool {
        self.voters.contains(&node) || self.learners.contains(&node)
    }
}

/// What happened to a configuration, for [`Context::configuration`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigurationEvent {
    /// The node starts, or starts again, using it: the one its disk holds,
    /// or an empty one if it does not know the members.
    Started,
    /// The node starts using it because it added its entry to the log.
    Adopted,
    /// The node goes back to it because a later one left the log.
    Reverted,
    /// A snapshot that the node just saved holds it, its own or the
    /// leader's. This alone does not change the one the node uses.
    Saved,
    /// The node uses the one that came with the leader's snapshot, which may
    /// be equal to the one it used before.
    Installed,
    /// The node applied its entry: it is committed.
    Committed,
}

/// A change of the cluster's members.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MembershipChange {
    /// Make a node, started with an empty disk, a voter. Its id must be
    /// higher than that of every node that was ever a member.
    Add(NodeId),
    /// Remove a voter or a learner.
    Remove(NodeId),
}

/// The role of a node in a protocol with a leader, such as Raft.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// Follows a leader.
    Follower,
    /// Asks the others to elect it.
    Candidate,
    /// Receives the clients' operations and replicates them.
    Leader,
}

impl Role {
    /// The role's name, as traces write it.
    pub fn name(self) -> &'static str {
        match self {
            Role::Follower => "follower",
            Role::Candidate => "candidate",
            Role::Leader => "leader",
        }
    }
}

/// A log entry a node applied, as it reports it with [`Context::applied`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Applied {
    /// The entry's position in the log, from 1.
    pub index: u64,
    /// The term in which a leader created the entry.
    pub term: u64,
    /// The client operation the entry holds, or `None` for an entry with no
    /// operation, such as the empty entry a new Raft leader appends.
    pub operation: Option<(Session, Command)>,
    /// Whether the operation took effect. `false` when it repeats an
    /// operation the node had already applied, which is answered from the
    /// session's remembered result instead.
    pub effective: bool,
}

/// What happened to a snapshot, as a node reports it with
/// [`Context::snapshot`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapshotKind {
    /// The node saved its own state up to the entry.
    Taken,
    /// The node replaced its state with a snapshot the leader sent.
    Installed,
    /// The node started from a snapshot it had saved before.
    Loaded,
}

/// A snapshot a node took, installed or loaded: the state of its state
/// machine after the entry at `index`, of `term`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Snapshot {
    pub kind: SnapshotKind,
    pub index: u64,
    pub term: u64,
}

/// A message nodes exchange.
pub trait Message: Clone + Debug {
    /// A short name for the kind of message, such as `"Replicate"`, shown in
    /// traces.
    fn name(&self) -> &'static str;
}

/// What a node can do while it handles an event.
pub trait Context<M: Message> {
    /// The id of the node handling the event.
    fn id(&self) -> NodeId;

    /// The ids of every node in the cluster, this one included, in order.
    fn nodes(&self) -> &[NodeId];

    /// The current time in milliseconds since the start of the run.
    fn now(&self) -> u64;

    /// Sends `message` to node `to`. The network may delay or lose it.
    fn send(&mut self, to: NodeId, message: M);

    /// Calls [`Node::on_timer`] with `timer` after `delay` milliseconds,
    /// unless the node crashes first.
    fn set_timer(&mut self, delay: u64, timer: TimerId);

    /// Answers the client request `request`. A node answers only requests
    /// it received, each at most once.
    fn respond(&mut self, request: RequestId, result: Result<Response, Error>);

    /// A random number. In the simulator it comes from the run's seed.
    fn random(&mut self) -> u64;

    /// Reports that this node now has `role` in `term`. A protocol with a
    /// leader calls it on every change of role or term, so that the
    /// simulator can check that each term has at most one leader.
    fn role_changed(&mut self, role: Role, term: u64);

    /// Reports that this node applied a log entry. A protocol with a log
    /// calls it for every entry it applies, in order, so that the simulator
    /// can check that all nodes apply the same entries and each operation
    /// at most once.
    fn applied(&mut self, entry: Applied);

    /// Reports a snapshot. A protocol that cuts its log calls it when it
    /// takes, installs or starts from a snapshot. Does nothing by default.
    fn snapshot(&mut self, _snapshot: Snapshot) {}

    /// Reports that `event` happened to `configuration`, set by the log
    /// entry at `index`; or covered by a snapshot up to `index`; or, if
    /// `index` is 0, the one the cluster started with. A protocol whose
    /// members change calls it for every event, in order. Does nothing by
    /// default.
    fn configuration(
        &mut self,
        _event: ConfigurationEvent,
        _index: u64,
        _configuration: &Configuration,
    ) {
    }
}

/// Protocol code: a state machine driven by events.
///
/// Storage is handed to a node when it is created, by whoever creates it;
/// the simulator gives each node its own simulated disk, which survives
/// crashes.
pub trait Node {
    /// The messages this protocol exchanges.
    type Message: Message;

    /// The node starts, for the first time or after a crash.
    fn on_start<C: Context<Self::Message>>(&mut self, ctx: &mut C);

    /// A message from node `from` arrives.
    fn on_message<C: Context<Self::Message>>(
        &mut self,
        ctx: &mut C,
        from: NodeId,
        message: Self::Message,
    );

    /// A timer set with [`Context::set_timer`] fires.
    fn on_timer<C: Context<Self::Message>>(&mut self, ctx: &mut C, timer: TimerId);

    /// A client asks for `command`, as operation `session`. The node
    /// answers with [`Context::respond`], now or later, or never if it
    /// cannot. A node that is not the leader may answer
    /// [`Error::NotLeader`] at once.
    fn on_request<C: Context<Self::Message>>(
        &mut self,
        ctx: &mut C,
        request: RequestId,
        session: Session,
        command: Command,
    );

    /// Someone asks for a change of the cluster's members. The node answers
    /// with [`Context::respond`]: [`Response::Ok`] once the change is
    /// complete, or an error. A protocol whose members are fixed never
    /// answers, which is the default.
    fn on_membership_change<C: Context<Self::Message>>(
        &mut self,
        _ctx: &mut C,
        _request: RequestId,
        _change: MembershipChange,
    ) {
    }
}

//! The scheduler: runs a cluster, its network and its clients from a seed.

use std::collections::{BTreeMap, BTreeSet};

use drest_core::{
    Applied, ClientId, Command, Configuration, ConfigurationEvent, Context, Error,
    MembershipChange, Message, Node, NodeId, RequestId, Response, Role, Session, SnapshotKind,
    TimerId,
};
use drest_raft::{MAX_VOTERS, MIN_VOTERS};

use crate::checks::Safety;
use crate::disk::SimDisk;
use crate::history::{History, Stamp, Violation};
use crate::rng::{MAX_SEED, Rng};
use crate::trace::{Event, TraceWriter};

/// The replication protocol the nodes of a run use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Protocol {
    /// Raft ([`drest_raft::RaftNode`]).
    Raft,
    /// Naive replication, wrong on purpose ([`crate::naive`]).
    Naive,
}

impl Protocol {
    /// Every protocol, in the order the command line lists them.
    pub const ALL: [Protocol; 2] = [Protocol::Raft, Protocol::Naive];

    /// The protocol's name, as traces and the command line write it.
    pub fn name(self) -> &'static str {
        match self {
            Protocol::Raft => "raft",
            Protocol::Naive => "naive",
        }
    }

    /// The protocol called `name`, if there is one.
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.name() == name)
    }
}

/// The settings of a run. Every field has a default; see [`Config::new`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// Decides every random choice of the run.
    pub seed: u64,
    /// The protocol the nodes use. [`crate::simulate`] creates nodes of
    /// this protocol; [`run`] takes them from its factory, and only writes
    /// this name in the trace.
    pub protocol: Protocol,
    /// Number of nodes the cluster starts with, with ids from 1 to `nodes`.
    pub nodes: u64,
    /// The run stops after this many simulated milliseconds.
    pub duration: u64,
    /// Number of simulated clients.
    pub clients: u64,
    /// Clients use keys `k0` to `k{keys - 1}`.
    pub keys: u64,
    /// Shortest time a message takes, in milliseconds.
    pub min_delay: u64,
    /// Longest time a message takes, in milliseconds.
    pub max_delay: u64,
    /// Chance that the network loses a message between nodes, in
    /// millionths.
    pub drop_per_million: u64,
    /// How long a client waits for an answer before it tries the next node.
    /// A client told that a node is not the leader tries again at once.
    /// With naive replication it must be longer than `2 * max_delay`; see
    /// [`Config::validate`].
    pub client_timeout: u64,
    /// Shortest pause of a client between two operations.
    pub min_think: u64,
    /// Longest pause of a client between two operations.
    pub max_think: u64,
    /// Whether nodes crash and the network splits. Lost messages are
    /// governed by `drop_per_million` alone.
    pub faults: bool,
    /// Shortest time between two faults, in milliseconds.
    pub min_fault_interval: u64,
    /// Longest time between two faults, in milliseconds.
    pub max_fault_interval: u64,
    /// Chance that a crash is a power loss, which also loses what the disk
    /// had not synced, rather than the death of the process, in millionths.
    pub power_loss_per_million: u64,
    /// Shortest time a crashed node stays down.
    pub min_downtime: u64,
    /// Longest time a crashed node stays down.
    pub max_downtime: u64,
    /// Shortest time a partition lasts.
    pub min_partition: u64,
    /// Longest time a partition lasts.
    pub max_partition: u64,
    /// Whether nodes are added to the cluster and removed from it. Raft
    /// only, starting from 3 to 5 nodes.
    pub membership_changes: bool,
    /// Shortest time between two requests to change the members, in
    /// milliseconds.
    pub min_membership_interval: u64,
    /// Longest time between two requests to change the members.
    pub max_membership_interval: u64,
    /// How long the simulator waits for the answer to a change of members
    /// before it asks for another.
    pub membership_timeout: u64,
    /// Longest time a removed node keeps running, not knowing it was
    /// removed, before the simulator stops it. The shortest is 0.
    pub max_removal_delay: u64,
    /// Whether to record a trace.
    pub trace: bool,
}

impl Config {
    /// Default settings for `seed`: Raft on 3 nodes, 3 clients, 5 keys, 10 simulated
    /// seconds, messages taking 1 to 10 ms, 1% of them lost, clients
    /// waiting 100 ms for an answer and pausing 5 to 30 ms between
    /// operations, no trace.
    ///
    /// Faults: every 100 to 1,000 ms, either a node crashes (two times in
    /// three; half of the crashes are power losses) and restarts 100 to
    /// 1,000 ms later, or the network splits in two for 100 to 1,000 ms.
    ///
    /// The members are fixed; see [`Config::with_membership_changes`].
    pub fn new(seed: u64) -> Self {
        Self {
            seed,
            protocol: Protocol::Raft,
            nodes: 3,
            duration: 10_000,
            clients: 3,
            keys: 5,
            min_delay: 1,
            max_delay: 10,
            drop_per_million: 10_000,
            client_timeout: 100,
            min_think: 5,
            max_think: 30,
            faults: true,
            min_fault_interval: 100,
            max_fault_interval: 1_000,
            power_loss_per_million: 500_000,
            min_downtime: 100,
            max_downtime: 1_000,
            min_partition: 100,
            max_partition: 1_000,
            membership_changes: false,
            min_membership_interval: 500,
            max_membership_interval: 1_500,
            membership_timeout: 1_000,
            max_removal_delay: 300,
            trace: false,
        }
    }

    /// Turns every fault off: no crash, no partition, no lost message.
    pub fn without_faults(mut self) -> Self {
        self.faults = false;
        self.drop_per_million = 0;
        self
    }

    /// Turns membership changes on: every 500 to 1,500 ms, the simulator
    /// asks the leader to add a new node or to remove a member, unless it
    /// still waits for the answer to an earlier change, for up to 1,000 ms.
    /// A removed node stops within 300 ms.
    pub fn with_membership_changes(mut self) -> Self {
        self.membership_changes = true;
        self
    }

    /// How many ids there are for the nodes added during the run: one for
    /// each simulated second. No id is ever used twice.
    fn spare_ids(&self) -> u64 {
        if self.membership_changes {
            self.duration.div_ceil(1_000)
        } else {
            0
        }
    }

    /// Checks that the settings make sense.
    pub fn validate(&self) -> Result<(), String> {
        if self.seed > MAX_SEED {
            return Err(format!("the seed must be at most {MAX_SEED}"));
        }
        if self.nodes == 0 {
            return Err("there must be at least one node".into());
        }
        if self.keys == 0 {
            return Err("there must be at least one key".into());
        }
        if self.min_delay > self.max_delay
            || self.min_think > self.max_think
            || self.min_fault_interval > self.max_fault_interval
            || self.min_downtime > self.max_downtime
            || self.min_partition > self.max_partition
            || self.min_membership_interval > self.max_membership_interval
        {
            return Err("a minimum is larger than its maximum".into());
        }
        let times = [
            self.duration,
            self.max_delay,
            self.max_think,
            self.client_timeout,
            self.max_fault_interval,
            self.max_downtime,
            self.max_partition,
            self.max_membership_interval,
            self.membership_timeout,
            self.max_removal_delay,
        ];
        if times.iter().any(|&t| t > MAX_TIME) {
            return Err(format!("times must be at most {MAX_TIME} ms"));
        }
        if self.min_fault_interval == 0 {
            return Err("faults need at least 1 ms between them".into());
        }
        if self.drop_per_million > 1_000_000 || self.power_loss_per_million > 1_000_000 {
            return Err("a probability is above one million per million".into());
        }
        if self.membership_changes {
            if self.protocol != Protocol::Raft {
                return Err("only Raft can change its members".into());
            }
            if !(MIN_VOTERS as u64..=MAX_VOTERS as u64).contains(&self.nodes) {
                return Err(format!(
                    "membership changes need {MIN_VOTERS} to {MAX_VOTERS} nodes at the start"
                ));
            }
            if self.min_membership_interval == 0 {
                return Err("membership changes need at least 1 ms between them".into());
            }
            if self.duration > MAX_MEMBERSHIP_DURATION {
                return Err(format!(
                    "a run with membership changes lasts at most {MAX_MEMBERSHIP_DURATION} ms"
                ));
            }
        }
        // Naive replication ignores sessions: a request the client gave up
        // on must reach its node before the retry is sent, or it could take
        // effect after the operation was answered, and the checker would
        // rightly call that a lost write. Raft applies each operation once.
        if self.protocol == Protocol::Naive
            && self.client_timeout <= self.max_delay.saturating_mul(2)
        {
            return Err("the client timeout must be longer than two message delays".into());
        }
        Ok(())
    }
}

/// The longest time any setting may give, in milliseconds: about 35
/// years. The simulator adds such times to the clock, and keeping each of
/// them below 2^40 keeps the sums far from overflowing.
pub const MAX_TIME: u64 = 1 << 40;

/// The longest run with membership changes, in milliseconds. Every
/// simulated second has a node id of its own, and all are created at the
/// start.
pub const MAX_MEMBERSHIP_DURATION: u64 = 1_000_000;

/// Counts of what happened in a run.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Stats {
    /// Messages sent between nodes.
    pub messages_sent: u64,
    /// Messages that never arrived, for any reason: lost by the network,
    /// stopped by a partition, or meant for a node that crashed.
    pub messages_dropped: u64,
    /// Of those, the messages the network lost at random
    /// ([`Config::drop_per_million`]).
    pub messages_lost_by_network: u64,
    /// Requests sent by clients, retries included.
    pub requests: u64,
    /// Operations that received an answer.
    pub operations_completed: u64,
    /// Nodes whose process died, keeping their whole disk.
    pub process_crashes: u64,
    /// Nodes that lost power, and with it what their disk had not synced.
    pub power_losses: u64,
    /// Crashed nodes that started again.
    pub restarts: u64,
    /// Times the network split in two.
    pub partitions: u64,
    /// Times a split network healed.
    pub heals: u64,
    /// Crashes and power losses of the current leader: the running node
    /// that last reported leading the highest term.
    pub leader_crashes: u64,
    /// Partitions that left the current leader on the side without a
    /// majority.
    pub leaders_cut_off: u64,
    /// Log entries applied whose operation had been applied already, so
    /// the client session kept it from taking effect again.
    pub duplicates_skipped: u64,
    /// Snapshots nodes took of their own state.
    pub snapshots_taken: u64,
    /// Snapshots followers installed from the leader.
    pub snapshots_installed: u64,
    /// Node starts and restarts that began from a saved snapshot.
    pub starts_from_snapshot: u64,
    /// Log entries applied that carry a `get`, counted once per node that
    /// applies them. Raft reads skip the log, so it stays 0 for Raft.
    pub gets_applied: u64,
    /// Operations answered after the client had timed out on them at least
    /// once and sent them again.
    pub answered_after_timeout: u64,
    /// Added nodes that became voters.
    pub voters_added: u64,
    /// Voters removed from the cluster, leaders included.
    pub voters_removed: u64,
    /// Leaders that removed themselves.
    pub leaders_removed: u64,
    /// Times the cluster reached 5 voters.
    pub grown_to_five: u64,
    /// Times the cluster went back to 3 voters after it had reached 5.
    pub back_to_three: u64,
}

/// The outcome of a run.
#[derive(Debug, Clone)]
pub struct Report {
    /// The seed of the run.
    pub seed: u64,
    /// What the checks found: lost writes, two leaders in a term, different
    /// entries at one index and operations applied twice, in the order they
    /// happened, then the keys whose operations are not linearizable.
    pub violations: Vec<Violation>,
    /// The trace, if [`Config::trace`] was set.
    pub trace: Option<String>,
    /// Counts of what happened.
    pub stats: Stats,
    /// Every client operation.
    pub history: History,
}

/// Runs a cluster with the settings in `config`. `factory` creates node
/// `id` on its disk.
///
/// The same configuration and the same factory always give the same
/// report, trace included.
///
/// # Panics
///
/// If [`Config::validate`] rejects `config`.
pub fn run<N, F>(config: &Config, factory: F) -> Report
where
    N: Node,
    F: FnMut(NodeId, SimDisk) -> N,
{
    if let Err(problem) = config.validate() {
        panic!("invalid simulation settings: {problem}");
    }
    Simulation::new(config.clone(), factory).run()
}

/// Something scheduled to happen.
enum Step<M> {
    Start {
        node: NodeId,
        restart: bool,
    },
    Fault,
    Heal,
    /// Time to ask for a change of the members.
    ChangeMembers,
    /// A node that is no longer a member stops for good.
    Remove {
        node: NodeId,
    },
    Deliver {
        id: u64,
        from: NodeId,
        to: NodeId,
        message: M,
        lost: bool,
        /// The recipient's life when the message was sent: a message sent
        /// to a life that has ended since is lost.
        incarnation: u64,
    },
    Timer {
        node: NodeId,
        incarnation: u64,
        timer: TimerId,
    },
    ClientNext {
        client: usize,
    },
    RequestArrives {
        request: RequestId,
        node: NodeId,
        session: Session,
        command: Command,
        incarnation: u64,
    },
    ResponseArrives {
        client: usize,
        request: RequestId,
        node: NodeId,
        result: Result<Response, Error>,
    },
    ClientTimeout {
        client: usize,
        request: RequestId,
    },
}

struct Slot<N> {
    node: Option<N>,
    /// Counts starts, so that timers set before a crash never fire after it.
    incarnation: u64,
    disk: SimDisk,
    /// Whether the node was removed from the cluster and stopped, for good.
    removed: bool,
}

struct Client {
    id: ClientId,
    /// The operation in progress, as an index into the history.
    operation: Option<usize>,
    /// The number of the operation in progress, or of the last one.
    seq: u64,
    /// The node the operation was last sent to, if it was sent yet.
    last_node: Option<NodeId>,
    /// Whether the client timed out on the operation in progress.
    timed_out: bool,
    /// The request the client is waiting for.
    waiting_for: Option<RequestId>,
}

/// What a node asked for while it handled an event.
enum Action<M> {
    Send(NodeId, M),
    SetTimer(u64, TimerId),
    Respond(RequestId, Result<Response, Error>),
    RoleChanged(Role, u64),
    Applied(Applied),
    Snapshot(drest_core::Snapshot),
    Configuration(ConfigurationEvent, u64, Configuration),
}

struct Ctx<'a, M> {
    id: NodeId,
    nodes: &'a [NodeId],
    now: u64,
    rng: &'a mut Rng,
    actions: Vec<Action<M>>,
}

impl<M: Message> Context<M> for Ctx<'_, M> {
    fn id(&self) -> NodeId {
        self.id
    }

    fn nodes(&self) -> &[NodeId] {
        self.nodes
    }

    fn now(&self) -> u64 {
        self.now
    }

    fn send(&mut self, to: NodeId, message: M) {
        self.actions.push(Action::Send(to, message));
    }

    fn set_timer(&mut self, delay: u64, timer: TimerId) {
        self.actions.push(Action::SetTimer(delay, timer));
    }

    fn respond(&mut self, request: RequestId, result: Result<Response, Error>) {
        self.actions.push(Action::Respond(request, result));
    }

    fn random(&mut self) -> u64 {
        self.rng.next_u64()
    }

    fn role_changed(&mut self, role: Role, term: u64) {
        self.actions.push(Action::RoleChanged(role, term));
    }

    fn applied(&mut self, entry: Applied) {
        self.actions.push(Action::Applied(entry));
    }

    fn snapshot(&mut self, snapshot: drest_core::Snapshot) {
        self.actions.push(Action::Snapshot(snapshot));
    }

    fn configuration(
        &mut self,
        event: ConfigurationEvent,
        index: u64,
        configuration: &Configuration,
    ) {
        self.actions
            .push(Action::Configuration(event, index, configuration.clone()));
    }
}

struct Simulation<N: Node, F> {
    config: Config,
    factory: F,
    rng: Rng,
    now: u64,
    /// Pending steps, ordered by time, then by the order they were
    /// scheduled.
    queue: BTreeMap<(u64, u64), Step<N::Message>>,
    scheduled: u64,
    processed: u64,
    /// Every node that can exist in the run.
    node_ids: Vec<NodeId>,
    slots: Vec<Slot<N>>,
    clients: Vec<Client>,
    /// For each request no node has answered yet, the client that sent it
    /// and the node it was sent to. A request the client gave up on stays
    /// here, so that a late answer is still recorded in the trace.
    requests: BTreeMap<RequestId, (usize, NodeId)>,
    /// For each change of members not answered yet, the node asked.
    changes: BTreeMap<RequestId, NodeId>,
    next_message: u64,
    next_request: u64,
    next_value: u64,
    history: History,
    safety: Safety,
    /// Every violation found so far, from all checks, in order.
    violations: Vec<Violation>,
    stats: Stats,
    trace: Option<TraceWriter>,
    /// While the network is split, one side of it; the other side is every
    /// other node.
    partition: Option<BTreeSet<NodeId>>,
    /// The nodes that are up and last reported being the leader, with the
    /// term they lead. A deposed leader stays here until it hears of a newer
    /// term; the current leader is the one with the highest term.
    leaders: BTreeMap<NodeId, u64>,
    /// The members of the cluster: the last configuration a node applied,
    /// and the index of its entry.
    members: (u64, Configuration),
    /// The change of members not answered yet, and when it was asked for.
    change: Option<(RequestId, u64)>,
    /// The new node that was started but is not a member yet.
    joining: Option<NodeId>,
    /// The id of the next new node.
    next_node: NodeId,
}

impl<N, F> Simulation<N, F>
where
    N: Node,
    F: FnMut(NodeId, SimDisk) -> N,
{
    fn new(config: Config, factory: F) -> Self {
        let node_ids: Vec<NodeId> = (1..=config.nodes + config.spare_ids()).collect();
        let trace = config
            .trace
            .then(|| TraceWriter::new(&node_ids, config.seed, config.protocol.name()));
        Self {
            rng: Rng::new(config.seed),
            now: 0,
            queue: BTreeMap::new(),
            scheduled: 0,
            processed: 0,
            slots: node_ids
                .iter()
                .map(|_| Slot {
                    node: None,
                    incarnation: 0,
                    disk: SimDisk::new(),
                    removed: false,
                })
                .collect(),
            node_ids,
            clients: (1..=config.clients)
                .map(|id| Client {
                    id,
                    operation: None,
                    seq: 0,
                    last_node: None,
                    timed_out: false,
                    waiting_for: None,
                })
                .collect(),
            requests: BTreeMap::new(),
            changes: BTreeMap::new(),
            next_message: 1,
            next_request: 1,
            next_value: 1,
            history: History::new(),
            safety: Safety::new(),
            violations: Vec::new(),
            stats: Stats::default(),
            trace,
            partition: None,
            leaders: BTreeMap::new(),
            members: (0, Configuration::of_voters(1..=config.nodes)),
            change: None,
            joining: None,
            next_node: config.nodes + 1,
            factory,
            config,
        }
    }

    fn run(mut self) -> Report {
        for node in 1..=self.config.nodes {
            self.schedule(
                0,
                Step::Start {
                    node,
                    restart: false,
                },
            );
        }
        if self.config.faults {
            let first = self.fault_interval();
            self.schedule(first, Step::Fault);
        }
        if self.config.membership_changes {
            let first = self.membership_interval();
            self.schedule(first, Step::ChangeMembers);
        }
        for client in 0..self.clients.len() {
            let pause = self.think();
            self.schedule(pause, Step::ClientNext { client });
        }

        while let Some(entry) = self.queue.first_entry() {
            let (time, _) = *entry.key();
            if time > self.config.duration {
                break;
            }
            let step = entry.remove();
            self.now = time;
            self.processed += 1;
            self.handle(step);
        }
        for violation in crate::linearizability::check(self.history.operations()) {
            self.report(violation);
        }

        Report {
            seed: self.config.seed,
            violations: self.violations,
            trace: self.trace.map(TraceWriter::into_text),
            stats: self.stats,
            history: self.history,
        }
    }

    fn handle(&mut self, step: Step<N::Message>) {
        match step {
            Step::Start { node, restart } => {
                // A node removed while it was down does not come back.
                if !self.slot(node).removed {
                    self.start(node, restart);
                }
            }
            Step::Fault => {
                if self.rng.below(3) < 2 {
                    self.crash_a_node();
                } else if self.partition.is_none() && self.present().len() > 1 {
                    self.split_the_network();
                }
                let next = self.fault_interval();
                self.schedule(self.now + next, Step::Fault);
            }
            Step::Heal => {
                self.partition = None;
                self.stats.heals += 1;
                self.record(Event::NetworkHealed);
            }
            Step::ChangeMembers => {
                self.change_members();
                let next = self.membership_interval();
                self.schedule(self.now + next, Step::ChangeMembers);
            }
            Step::Remove { node } => {
                self.leaders.remove(&node);
                let slot = self.slot_mut(node);
                slot.node = None;
                slot.removed = true;
                slot.disk = SimDisk::new();
                self.record(Event::NodeRemoved { node });
            }
            Step::Deliver {
                id,
                from,
                to,
                message,
                lost,
                incarnation,
            } => {
                if lost || !self.alive(to, incarnation) || !self.reachable(from, to) {
                    self.stats.messages_dropped += 1;
                    if lost {
                        self.stats.messages_lost_by_network += 1;
                    }
                    self.record(Event::MessageDropped { node: to, id });
                } else {
                    self.record(Event::MessageDelivered { node: to, id });
                    self.with_node(to, |n, ctx| n.on_message(ctx, from, message));
                }
            }
            Step::Timer {
                node,
                incarnation,
                timer,
            } => {
                if self.alive(node, incarnation) {
                    self.with_node(node, |n, ctx| n.on_timer(ctx, timer));
                }
            }
            Step::ClientNext { client } => {
                let command = self.next_command();
                let at = self.stamp();
                let id = self.clients[client].id;
                let operation = self.history.invoke(id, command, at);
                let state = &mut self.clients[client];
                state.operation = Some(operation);
                state.seq += 1;
                state.last_node = None;
                state.timed_out = false;
                self.send_request(client, None);
            }
            Step::RequestArrives {
                request,
                node,
                session,
                command,
                incarnation,
            } => {
                if self.alive(node, incarnation) {
                    self.with_node(node, |n, ctx| n.on_request(ctx, request, session, command));
                }
            }
            Step::ResponseArrives {
                client,
                request,
                node,
                result,
            } => {
                let state = &mut self.clients[client];
                if state.waiting_for != Some(request) {
                    return; // The client gave up on this request already.
                }
                if let Err(Error::NotLeader { leader }) = result {
                    // Not an answer to the operation: try the leader named,
                    // or the next node, now.
                    self.send_request(client, leader);
                    return;
                }
                let operation = state
                    .operation
                    .take()
                    .expect("a waiting client has an operation");
                state.waiting_for = None;
                self.stats.operations_completed += 1;
                if state.timed_out {
                    self.stats.answered_after_timeout += 1;
                }
                let at = self.stamp();
                if let Some(violation) = self.history.complete(operation, at, node, result) {
                    self.report(violation);
                }
                let pause = self.think();
                self.schedule(self.now + pause, Step::ClientNext { client });
            }
            Step::ClientTimeout { client, request } => {
                if self.clients[client].waiting_for == Some(request) {
                    self.clients[client].timed_out = true;
                    self.send_request(client, None);
                }
            }
        }
    }

    fn start(&mut self, node: NodeId, restart: bool) {
        let disk = self.slot(node).disk.clone();
        let created = (self.factory)(node, disk);
        let slot = self.slot_mut(node);
        slot.node = Some(created);
        slot.incarnation += 1;
        if restart {
            self.safety.restarted(node);
            self.stats.restarts += 1;
            self.record(Event::NodeRestarted { node });
        } else {
            self.record(Event::NodeStarted { node });
        }
        self.with_node(node, |n, ctx| n.on_start(ctx));
    }

    /// Asks the leader to add a new node or to remove a member, at random,
    /// among the changes that leave 3 to 5 voters.
    fn change_members(&mut self) {
        if let Some((_, asked)) = self.change
            && self.now < asked + self.config.membership_timeout
        {
            return;
        }
        self.change = None;
        let Some(leader) = self.current_leader() else {
            return;
        };
        let Configuration {
            voters, learners, ..
        } = &self.members.1;
        // Without a spare voter, only a learner can leave.
        let removable: Vec<NodeId> = if voters.len() > MIN_VOTERS {
            voters.union(learners).copied().collect()
        } else {
            learners.iter().copied().collect()
        };
        let can_add = voters.len() + learners.len() < MAX_VOTERS
            && (self.joining.is_some() || self.next_node <= self.node_ids.len() as u64);
        if !can_add && removable.is_empty() {
            return;
        }
        let change = if can_add && (removable.is_empty() || self.rng.below(2) == 0) {
            // A new node the leader did not add when asked before is still
            // new, and still waiting.
            let node = self.joining.unwrap_or(self.next_node);
            if self.joining.is_none() {
                self.next_node += 1;
                self.joining = Some(node);
                self.start(node, false);
            }
            MembershipChange::Add(node)
        } else {
            MembershipChange::Remove(removable[self.rng.below(removable.len() as u64) as usize])
        };
        let request = self.next_request;
        self.next_request += 1;
        self.change = Some((request, self.now));
        self.changes.insert(request, leader);
        self.with_node(leader, |n, ctx| {
            n.on_membership_change(ctx, request, change);
        });
    }

    /// `node` applied the configuration at `index`. The first to do so
    /// changes the members of the cluster.
    fn members_committed(&mut self, node: NodeId, index: u64, next: Configuration) {
        if index <= self.members.0 {
            return;
        }
        let (_, before) = std::mem::replace(&mut self.members, (index, next));
        let next = &self.members.1;
        let left: Vec<NodeId> = before
            .voters
            .union(&before.learners)
            .copied()
            .filter(|&n| !next.contains(n))
            .collect();
        let voters_left = left.iter().filter(|n| before.voters.contains(n)).count();
        self.stats.voters_removed += voters_left as u64;
        self.stats.voters_added += next.voters.difference(&before.voters).count() as u64;
        if before.voters.len() < MAX_VOTERS && next.voters.len() == MAX_VOTERS {
            self.stats.grown_to_five += 1;
        }
        if before.voters.len() > MIN_VOTERS
            && next.voters.len() == MIN_VOTERS
            && self.stats.grown_to_five > self.stats.back_to_three
        {
            self.stats.back_to_three += 1;
        }
        if self.joining.is_some_and(|n| next.contains(n)) {
            self.joining = None;
        }
        if left.contains(&node) && self.leaders.contains_key(&node) {
            self.stats.leaders_removed += 1;
        }
        for node in left {
            let delay = self.rng.between(0, self.config.max_removal_delay);
            self.schedule(self.now + delay, Step::Remove { node });
        }
    }

    /// Sends the client's operation to node `to`, if it is a member, or else
    /// to the next member in turn: the lowest id first, and so on, around
    /// the cluster.
    fn send_request(&mut self, client: usize, to: Option<NodeId>) {
        let state = &mut self.clients[client];
        let operation = state.operation.expect("only a busy client sends requests");
        let members = &self.members.1;
        let node = to.filter(|&n| members.contains(n)).unwrap_or_else(|| {
            let last = state.last_node.unwrap_or(0);
            let mut ids = members.voters.union(&members.learners).copied();
            let first = members.voters.union(&members.learners).next();
            ids.find(|&id| id > last)
                .or(first.copied())
                .expect("a cluster has members")
        });
        state.last_node = Some(node);
        let session = Session {
            client: state.id,
            seq: state.seq,
        };
        let request = self.next_request;
        self.next_request += 1;
        state.waiting_for = Some(request);
        self.requests.insert(request, (client, node));
        self.stats.requests += 1;

        let command = self.history.operations()[operation].command.clone();
        let (op, key, value) = match &command {
            Command::Put { key, value } => ("put", key, Some(text(value))),
            Command::Get { key } => ("get", key, None),
            Command::Delete { key } => ("delete", key, None),
        };
        self.record(Event::ClientRequest {
            node,
            id: request,
            client: session.client,
            seq: session.seq,
            op,
            key: text(key),
            value,
        });
        let delay = self.delay();
        let incarnation = self.slot(node).incarnation;
        self.schedule(
            self.now + delay,
            Step::RequestArrives {
                request,
                node,
                session,
                command,
                incarnation,
            },
        );
        self.schedule(
            self.now + self.config.client_timeout,
            Step::ClientTimeout { client, request },
        );
    }

    /// Runs `f` on node `id` with a fresh context, then carries out what
    /// the node asked for.
    fn with_node(&mut self, id: NodeId, f: impl FnOnce(&mut N, &mut Ctx<'_, N::Message>)) {
        let index = self.index(id);
        let Some(node) = self.slots[index].node.as_mut() else {
            return;
        };
        let mut ctx = Ctx {
            id,
            nodes: &self.node_ids,
            now: self.now,
            rng: &mut self.rng,
            actions: Vec::new(),
        };
        f(node, &mut ctx);
        let actions = ctx.actions;
        for action in actions {
            self.carry_out(id, action);
        }
    }

    fn carry_out(&mut self, from: NodeId, action: Action<N::Message>) {
        match action {
            Action::Send(to, message) => {
                assert!(
                    self.node_ids.contains(&to),
                    "node {from} sent a message to unknown node {to}"
                );
                let id = self.next_message;
                self.next_message += 1;
                self.stats.messages_sent += 1;
                self.record(Event::MessageSent {
                    node: from,
                    id,
                    to,
                    name: message.name().to_string(),
                });
                let delay = self.delay();
                let lost = self.rng.chance(self.config.drop_per_million);
                let incarnation = self.slot(to).incarnation;
                self.schedule(
                    self.now + delay,
                    Step::Deliver {
                        id,
                        from,
                        to,
                        message,
                        lost,
                        incarnation,
                    },
                );
            }
            Action::SetTimer(delay, timer) => {
                let incarnation = self.slot(from).incarnation;
                let Some(time) = self.now.checked_add(delay) else {
                    panic!("node {from} set a timer {delay} ms ahead, past the end of time");
                };
                self.schedule(
                    time,
                    Step::Timer {
                        node: from,
                        incarnation,
                        timer,
                    },
                );
            }
            Action::Respond(request, _) if self.changes.contains_key(&request) => {
                let asked = self.changes.remove(&request);
                assert_eq!(
                    asked,
                    Some(from),
                    "node {from} answered change {request}, which was sent to another node"
                );
                // Whatever the answer, another change can be asked for. What
                // became of this one shows in the entries nodes apply.
                if self.change.is_some_and(|(waiting, _)| waiting == request) {
                    self.change = None;
                }
            }
            Action::Respond(request, result) => {
                let Some((client, sent_to)) = self.requests.remove(&request) else {
                    panic!(
                        "node {from} answered request {request}, which is not waiting for an answer"
                    );
                };
                assert_eq!(
                    sent_to, from,
                    "node {from} answered request {request}, which was sent to node {sent_to}"
                );
                let value = match &result {
                    Ok(Response::Value(value)) => Some(value.as_deref().map(text)),
                    _ => None,
                };
                let leader = match &result {
                    Err(Error::NotLeader { leader }) => *leader,
                    _ => None,
                };
                if let Some(leader) = leader {
                    assert!(
                        self.node_ids.contains(&leader),
                        "node {from} named unknown node {leader} as the leader"
                    );
                }
                self.record(Event::ClientResponse {
                    node: from,
                    id: request,
                    ok: result.is_ok(),
                    value,
                    leader,
                });
                let delay = self.delay();
                self.schedule(
                    self.now + delay,
                    Step::ResponseArrives {
                        client,
                        request,
                        node: from,
                        result,
                    },
                );
            }
            Action::RoleChanged(role, term) => {
                if role == Role::Leader {
                    self.leaders.insert(from, term);
                } else {
                    self.leaders.remove(&from);
                }
                self.record(Event::RoleChanged {
                    node: from,
                    role: role.name(),
                    term,
                });
                if let Some(violation) = self.safety.role_changed(self.now, from, role, term) {
                    self.report(violation);
                }
            }
            Action::Snapshot(snapshot) => {
                let drest_core::Snapshot { kind, index, term } = snapshot;
                match kind {
                    SnapshotKind::Taken => {
                        self.stats.snapshots_taken += 1;
                        self.record(Event::SnapshotTaken {
                            node: from,
                            index,
                            term,
                        });
                    }
                    SnapshotKind::Installed => {
                        self.stats.snapshots_installed += 1;
                        self.safety.snapshot_restored(from, index);
                        self.record(Event::SnapshotInstalled {
                            node: from,
                            index,
                            term,
                        });
                    }
                    // Not a trace event: the trace shows the restart, and
                    // the node's first applied entry after it.
                    SnapshotKind::Loaded => {
                        self.stats.starts_from_snapshot += 1;
                        self.safety.snapshot_restored(from, index);
                    }
                }
            }
            Action::Configuration(event, index, configuration) => {
                let used = self.safety.configuration(from).cloned().unwrap_or_default();
                let in_use = !matches!(
                    event,
                    ConfigurationEvent::Committed | ConfigurationEvent::Saved
                );
                if in_use && used != configuration {
                    self.record(Event::ConfigurationChanged {
                        node: from,
                        index,
                        voters: configuration.voters.iter().copied().collect(),
                        learners: configuration.learners.iter().copied().collect(),
                    });
                }
                if let Some(violation) =
                    self.safety
                        .configuration_event(self.now, from, event, index, &configuration)
                {
                    self.report(violation);
                }
                if event == ConfigurationEvent::Committed {
                    self.members_committed(from, index, configuration);
                }
            }
            Action::Applied(entry) => {
                self.record(Event::EntryApplied {
                    node: from,
                    index: entry.index,
                    term: entry.term,
                });
                if entry.operation.is_some() && !entry.effective {
                    self.stats.duplicates_skipped += 1;
                }
                if let Some((_, Command::Get { .. })) = &entry.operation {
                    self.stats.gets_applied += 1;
                }
                if let Some(violation) = self.safety.applied(self.now, from, &entry) {
                    self.report(violation);
                }
            }
        }
    }

    /// The node that leads the highest term any running node leads.
    fn current_leader(&self) -> Option<NodeId> {
        self.leaders
            .iter()
            .max_by_key(|&(node, term)| (*term, *node))
            .map(|(&node, _)| node)
    }

    /// Keeps `violation` and records it in the trace.
    fn report(&mut self, violation: Violation) {
        self.record(Event::Violation {
            description: violation.description.clone(),
        });
        self.violations.push(violation);
    }

    /// Crashes a random node that is up, as a process death or a power
    /// loss, and schedules its restart.
    fn crash_a_node(&mut self) {
        let up: Vec<NodeId> = self
            .node_ids
            .iter()
            .copied()
            .filter(|&id| self.slot(id).node.is_some())
            .collect();
        if up.is_empty() {
            return;
        }
        let node = up[self.rng.below(up.len() as u64) as usize];
        let power_loss = self.rng.chance(self.config.power_loss_per_million);
        if self.current_leader() == Some(node) {
            self.stats.leader_crashes += 1;
        }
        self.leaders.remove(&node);
        let index = self.index(node);
        let Simulation { slots, rng, .. } = self;
        let slot = &mut slots[index];
        slot.node = None;
        if power_loss {
            // A disk may write part of a pending write before power goes.
            slot.disk
                .with(|disk| disk.crash(|unsynced| rng.below(unsynced as u64 + 1) as usize));
            self.stats.power_losses += 1;
        } else {
            slot.disk.with(|disk| disk.restart_process());
            self.stats.process_crashes += 1;
        }
        self.record(Event::NodeCrashed { node, power_loss });
        let downtime = self
            .rng
            .between(self.config.min_downtime, self.config.max_downtime);
        self.schedule(
            self.now + downtime,
            Step::Start {
                node,
                restart: true,
            },
        );
    }

    /// The nodes that were started and not removed, up or down.
    fn present(&self) -> BTreeSet<NodeId> {
        self.node_ids
            .iter()
            .copied()
            .filter(|&id| self.slot(id).incarnation > 0 && !self.slot(id).removed)
            .collect()
    }

    /// Splits the nodes into two random groups, each with a node that was
    /// started, and schedules the heal. Nodes not started yet have a side
    /// too, for when they are.
    fn split_the_network(&mut self) {
        let present = self.present();
        let side = loop {
            let side: BTreeSet<NodeId> = self
                .node_ids
                .clone()
                .into_iter()
                .filter(|_| self.rng.below(2) == 0)
                .collect();
            if !present.is_disjoint(&side) && !present.is_subset(&side) {
                break side;
            }
        };
        let other: Vec<NodeId> = self
            .node_ids
            .iter()
            .copied()
            .filter(|id| !side.contains(id))
            .collect();
        if let Some(leader) = self.current_leader() {
            let voters = &self.members.1.voters;
            let with_leader = voters
                .iter()
                .filter(|voter| side.contains(voter) == side.contains(&leader))
                .count();
            if with_leader <= voters.len() / 2 {
                self.stats.leaders_cut_off += 1;
            }
        }
        let groups = vec![side.iter().copied().collect(), other];
        self.partition = Some(side);
        self.stats.partitions += 1;
        self.record(Event::NetworkPartitioned { groups });
        let length = self
            .rng
            .between(self.config.min_partition, self.config.max_partition);
        self.schedule(self.now + length, Step::Heal);
    }

    /// Whether `node` is up and still in the life `incarnation`. A node
    /// that is down, or has crashed and restarted since, is not.
    fn alive(&self, node: NodeId, incarnation: u64) -> bool {
        let slot = self.slot(node);
        slot.node.is_some() && slot.incarnation == incarnation
    }

    /// Whether a message from `from` can reach `to` now.
    fn reachable(&self, from: NodeId, to: NodeId) -> bool {
        self.partition
            .as_ref()
            .is_none_or(|side| side.contains(&from) == side.contains(&to))
    }

    fn fault_interval(&mut self) -> u64 {
        self.rng.between(
            self.config.min_fault_interval,
            self.config.max_fault_interval,
        )
    }

    fn membership_interval(&mut self) -> u64 {
        self.rng.between(
            self.config.min_membership_interval,
            self.config.max_membership_interval,
        )
    }

    fn next_command(&mut self) -> Command {
        let key = format!("k{}", self.rng.below(self.config.keys)).into_bytes();
        match self.rng.below(10) {
            0..5 => {
                let value = format!("v{}", self.next_value).into_bytes();
                self.next_value += 1;
                Command::Put { key, value }
            }
            5..9 => Command::Get { key },
            _ => Command::Delete { key },
        }
    }

    fn schedule(&mut self, time: u64, step: Step<N::Message>) {
        self.queue.insert((time, self.scheduled), step);
        self.scheduled += 1;
    }

    fn stamp(&self) -> Stamp {
        Stamp {
            time: self.now,
            seq: self.processed,
        }
    }

    fn delay(&mut self) -> u64 {
        self.rng
            .between(self.config.min_delay, self.config.max_delay)
    }

    fn think(&mut self) -> u64 {
        self.rng
            .between(self.config.min_think, self.config.max_think)
    }

    fn record(&mut self, event: Event) {
        if let Some(trace) = &mut self.trace {
            trace.push(self.now, &event);
        }
    }

    fn index(&self, id: NodeId) -> usize {
        (id - 1) as usize
    }

    fn slot(&self, id: NodeId) -> &Slot<N> {
        &self.slots[self.index(id)]
    }

    fn slot_mut(&mut self, id: NodeId) -> &mut Slot<N> {
        let index = self.index(id);
        &mut self.slots[index]
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

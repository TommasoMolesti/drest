//! Scripted scenarios of membership changes (milestone 5b, part 1): a small
//! cluster of real nodes, with the network, the clock and the timers moved
//! by hand. Includes oracle 6 of milestone 5b.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use drest_core::{
    Applied, Command, Configuration, ConfigurationEvent, Context, Error, MembershipChange, Node,
    NodeId, RequestId, Response, Role, Session, TimerId,
};
use drest_raft::RaftMessage::{self, AppendEntries, AppendResponse, RequestVote, Vote};
use drest_raft::log::{DurableState, Entry, Snapshot};
use drest_raft::{HEARTBEAT_INTERVAL, RaftNode, SNAPSHOT_INTERVAL};
use drest_storage::MemDisk;

/// The world of one node: records what it does.
#[derive(Default)]
struct World {
    id: NodeId,
    now: u64,
    sent: Vec<(NodeId, RaftMessage)>,
    /// The last timer set for an election, and for a heartbeat.
    election: Option<TimerId>,
    heartbeat: Option<TimerId>,
    applied: Vec<u64>,
    /// The last entry of each snapshot it took or installed.
    snapshots: Vec<u64>,
    /// The same, for each snapshot whose members it reported.
    saved: Vec<u64>,
    responses: Vec<(RequestId, Result<Response, Error>)>,
}

impl World {
    fn of(id: NodeId) -> Self {
        Self {
            id,
            ..Self::default()
        }
    }
}

impl Context<RaftMessage> for World {
    fn id(&self) -> NodeId {
        self.id
    }
    fn nodes(&self) -> &[NodeId] {
        panic!("Raft takes the members from its configuration")
    }
    fn now(&self) -> u64 {
        self.now
    }
    fn send(&mut self, to: NodeId, message: RaftMessage) {
        self.sent.push((to, message));
    }
    fn set_timer(&mut self, delay: u64, timer: TimerId) {
        if delay == HEARTBEAT_INTERVAL {
            self.heartbeat = Some(timer);
        } else {
            self.election = Some(timer);
        }
    }
    fn respond(&mut self, request: RequestId, result: Result<Response, Error>) {
        self.responses.push((request, result));
    }
    fn random(&mut self) -> u64 {
        0
    }
    fn role_changed(&mut self, _role: Role, _term: u64) {}
    fn applied(&mut self, entry: Applied) {
        self.applied.push(entry.index);
    }
    fn snapshot(&mut self, snapshot: drest_core::Snapshot) {
        self.snapshots.push(snapshot.index);
    }
    fn configuration(&mut self, event: ConfigurationEvent, index: u64, _: &Configuration) {
        if event == ConfigurationEvent::Saved {
            self.saved.push(index);
        }
    }
}

type Peer = (RaftNode<MemDisk>, World);

/// Nodes that exchange messages at once, unless one is cut off.
struct Cluster {
    nodes: BTreeMap<NodeId, Peer>,
    cut_off: BTreeSet<NodeId>,
    seq: u64,
}

impl Cluster {
    /// Nodes 1 to `n`, all voters, with node 1 the leader of term 1 and its
    /// empty entry committed everywhere.
    fn new(n: NodeId) -> Self {
        let mut cluster = Self {
            nodes: BTreeMap::new(),
            cut_off: BTreeSet::new(),
            seq: 0,
        };
        for id in 1..=n {
            let node = RaftNode::bootstrap(MemDisk::new(), 1..=n).unwrap();
            cluster.start(id, node);
        }
        cluster.elect(1);
        cluster
    }

    fn start(&mut self, id: NodeId, mut node: RaftNode<MemDisk>) {
        let mut world = World::of(id);
        node.on_start(&mut world);
        self.nodes.insert(id, (node, world));
    }

    /// Starts `id` with an empty disk, to be added.
    fn join(&mut self, id: NodeId) {
        self.start(id, RaftNode::open(MemDisk::new()).unwrap());
    }

    fn node(&self, id: NodeId) -> &RaftNode<MemDisk> {
        &self.nodes[&id].0
    }

    fn act(&mut self, id: NodeId, act: impl FnOnce(&mut RaftNode<MemDisk>, &mut World)) {
        let (node, world) = self.nodes.get_mut(&id).unwrap();
        act(node, world);
    }

    /// Delivers every message, and those they cause, until none is left.
    fn settle(&mut self) {
        let mut queue = VecDeque::new();
        loop {
            for (&id, (_, world)) in &mut self.nodes {
                queue.extend(world.sent.drain(..).map(|(to, m)| (id, to, m)));
            }
            let Some((from, to, message)) = queue.pop_front() else {
                return;
            };
            if self.cut_off.contains(&from) || self.cut_off.contains(&to) {
                continue;
            }
            if let Some((node, world)) = self.nodes.get_mut(&to) {
                node.on_message(world, from, message);
            }
        }
    }

    /// Lets every node forget when it last heard from a leader.
    fn silence(&mut self) {
        for (_, world) in self.nodes.values_mut() {
            world.now += 1_000;
        }
    }

    fn time_out(&mut self, id: NodeId) {
        self.act(id, |node, world| {
            let timer = world.election.expect("an election timer");
            node.on_timer(world, timer);
        });
    }

    /// Makes `id` the leader after a silence, and tells the others what is
    /// committed.
    fn elect(&mut self, id: NodeId) {
        self.silence();
        self.time_out(id);
        self.settle();
        assert_eq!(self.node(id).role(), Role::Leader, "node {id}");
        self.beat(id);
    }

    fn beat(&mut self, id: NodeId) {
        self.act(id, |node, world| {
            let timer = world.heartbeat.expect("a heartbeat timer");
            node.on_timer(world, timer);
        });
        self.settle();
    }

    fn ask(&mut self, id: NodeId, request: RequestId, change: MembershipChange) {
        self.act(id, |node, world| {
            node.on_membership_change(world, request, change);
        });
    }

    /// Asks for `change`, delivers everything and returns the answer.
    fn change(&mut self, id: NodeId, change: MembershipChange) -> Option<Result<Response, Error>> {
        self.ask(id, 1_000, change);
        self.settle();
        let answer = self.answer(id, 1_000);
        self.nodes.get_mut(&id).unwrap().1.responses.clear();
        answer
    }

    fn answer(&self, id: NodeId, request: RequestId) -> Option<Result<Response, Error>> {
        let responses = &self.nodes[&id].1.responses;
        let mut answers = responses.iter().filter(|(r, _)| *r == request);
        let answer = answers.next().map(|(_, result)| result.clone());
        assert_eq!(answers.next(), None, "request {request} answered twice");
        answer
    }

    fn put(&mut self, id: NodeId) {
        self.seq += 1;
        let session = Session {
            client: 1,
            seq: self.seq,
        };
        self.act(id, |node, world| {
            node.on_request(world, session.seq, session, put(session.seq));
        });
    }

    fn members(&self, id: NodeId) -> (Vec<NodeId>, Vec<NodeId>) {
        lists(self.node(id).configuration())
    }
}

fn lists(configuration: &Configuration) -> (Vec<NodeId>, Vec<NodeId>) {
    (
        configuration.voters.iter().copied().collect(),
        configuration.learners.iter().copied().collect(),
    )
}

fn put(value: u64) -> Command {
    Command::Put {
        key: b"k".to_vec(),
        value: value.to_string().into_bytes(),
    }
}

const ADD_4: MembershipChange = MembershipChange::Add(4);
const DONE: Option<Result<Response, Error>> = Some(Ok(Response::Ok));
const BUSY: Option<Result<Response, Error>> = Some(Err(Error::Busy));
const REFUSED: Option<Result<Response, Error>> = Some(Err(Error::ChangeRefused));

#[test]
fn an_added_node_is_a_learner_until_it_has_caught_up() {
    let mut c = Cluster::new(3);
    c.put(1);
    c.settle();
    // Node 4 is not reachable yet: it is added, but cannot catch up.
    c.join(4);
    c.cut_off.insert(4);
    c.ask(1, 50, ADD_4);
    c.settle();
    assert_eq!(c.members(1), (vec![1, 2, 3], vec![4]));
    assert_eq!(c.members(2), (vec![1, 2, 3], vec![4]));
    assert_eq!(c.answer(1, 50), None, "not a voter yet");
    c.cut_off.remove(&4);
    c.beat(1);
    assert_eq!(c.answer(1, 50), DONE);
    c.beat(1);
    for id in 1..=4 {
        assert_eq!(c.members(id), (vec![1, 2, 3, 4], vec![]), "node {id}");
    }
    assert_eq!(c.node(4).last_applied(), c.node(1).last_applied());
}

#[test]
fn a_learner_does_not_count_for_majorities() {
    let mut c = Cluster::new(3);
    c.join(4);
    // Only the learner can answer the leader. The entry that adds it stays
    // uncommitted, so the leader cannot make it a voter.
    c.cut_off = BTreeSet::from([2, 3]);
    let before = c.node(1).last_applied();
    c.ask(1, 50, ADD_4);
    c.put(1);
    c.beat(1);
    assert_eq!(c.node(4).log_len(), c.node(1).log_len(), "it holds the log");
    assert_eq!(c.node(1).last_applied(), before, "one voter of three");
    let session = Session { client: 2, seq: 1 };
    let get = Command::Get { key: b"k".to_vec() };
    c.act(1, |node, world| node.on_request(world, 60, session, get));
    c.settle();
    assert_eq!(c.answer(1, 60), None, "no majority confirmed the leader");
    assert_eq!(c.members(1), (vec![1, 2, 3], vec![4]), "still a learner");
    c.cut_off.clear();
    c.beat(1);
    assert!(c.node(1).last_applied() > before);
    assert!(matches!(c.answer(1, 60), Some(Ok(Response::Value(_)))));
    assert_eq!(c.answer(1, 50), DONE);
}

#[test]
fn a_learner_that_does_not_answer_holds_nothing_up() {
    let mut c = Cluster::new(3);
    // Node 4 was never started, and node 3 is down: two of three voters are
    // left, which is a majority. Two of four members would not be.
    c.ask(1, 50, ADD_4);
    c.settle();
    assert_eq!(c.members(1), (vec![1, 2, 3], vec![4]));
    c.cut_off.insert(3);
    let before = c.node(1).last_applied();
    c.put(1);
    c.settle();
    assert_eq!(c.node(1).last_applied(), before + 1);
}

#[test]
fn a_node_that_joins_waits_and_never_starts_an_election() {
    let mut c = Cluster::new(3);
    c.join(4);
    c.time_out(4);
    assert_eq!((c.node(4).role(), c.node(4).term()), (Role::Follower, 0));
    // Nor does a learner.
    c.cut_off = BTreeSet::from([2, 3]);
    c.act(4, |node, world| {
        let learner = Configuration {
            voters: BTreeSet::from([1, 2, 3]),
            learners: BTreeSet::from([4]),
            highest_id: 4,
        };
        node.on_message(
            world,
            1,
            append(1, 0, 0, vec![Entry::configuration(1, learner)], 0),
        );
    });
    c.silence();
    c.time_out(4);
    assert_eq!((c.node(4).role(), c.node(4).term()), (Role::Follower, 1));
}

#[test]
fn majorities_follow_the_number_of_voters() {
    let mut c = Cluster::new(3);
    c.join(4);
    assert_eq!(c.change(1, ADD_4), DONE);
    // Of 4 voters, 3 are a majority: 2 are not.
    c.cut_off = BTreeSet::from([3, 4]);
    let before = c.node(1).last_applied();
    c.put(1);
    c.settle();
    assert_eq!(c.node(1).last_applied(), before);
    c.cut_off = BTreeSet::from([4]);
    c.beat(1);
    assert_eq!(c.node(1).last_applied(), before + 1);
}

#[test]
fn a_follower_is_removed_and_no_longer_counts() {
    let mut c = Cluster::new(5);
    assert_eq!(c.change(1, MembershipChange::Remove(5)), DONE);
    assert_eq!(c.change(1, MembershipChange::Remove(4)), DONE);
    assert_eq!(c.members(1), (vec![1, 2, 3], vec![]));
    let sent_to_removed = |c: &mut Cluster| {
        c.act(1, |node, world| {
            let timer = world.heartbeat.unwrap();
            node.on_timer(world, timer);
        });
        let sent = &c.nodes[&1].1.sent;
        sent.iter().any(|(to, _)| [4, 5].contains(to))
    };
    assert!(!sent_to_removed(&mut c), "removed nodes get nothing");
    c.settle();
    // Two of the three left are a majority.
    c.cut_off = BTreeSet::from([3, 4, 5]);
    let before = c.node(1).last_applied();
    c.put(1);
    c.settle();
    assert_eq!(c.node(1).last_applied(), before + 1);
}

#[test]
fn a_leader_removes_itself_without_counting_itself_then_steps_down() {
    let mut c = Cluster::new(4);
    // Nodes 2, 3 and 4 will be the voters. Only node 2 is reachable: with
    // the leader that would be two of three, but the leader does not count.
    c.cut_off = BTreeSet::from([3, 4]);
    c.ask(1, 50, MembershipChange::Remove(1));
    c.put(1);
    let waiting = c.seq;
    c.settle();
    assert_eq!(c.answer(1, 50), None);
    assert_eq!(c.node(1).role(), Role::Leader, "leads until it commits");
    c.cut_off = BTreeSet::from([4]);
    c.beat(1);
    assert_eq!(c.answer(1, 50), DONE);
    assert_eq!(c.answer(1, waiting), DONE, "it committed with the removal");
    assert_eq!(c.node(1).role(), Role::Follower);
    // It never comes back on its own.
    c.silence();
    c.time_out(1);
    assert_eq!((c.node(1).role(), c.node(1).term()), (Role::Follower, 1));
    // The others elect a leader and go on without it.
    c.cut_off.clear();
    c.elect(2);
    assert_eq!(c.members(2), (vec![2, 3, 4], vec![]));
    let before = c.node(2).last_applied();
    c.put(2);
    c.settle();
    assert_eq!(c.node(2).last_applied(), before + 1);
}

#[test]
fn a_leader_that_steps_down_after_its_removal_answers_what_is_left() {
    let mut c = Cluster::new(4);
    c.ask(1, 50, MembershipChange::Remove(1));
    // Nodes 2 and 3 get the removal, but not the write after it.
    let removal = std::mem::take(&mut c.nodes.get_mut(&1).unwrap().1.sent);
    c.put(1);
    c.nodes.get_mut(&1).unwrap().1.sent = removal;
    let write = c.seq;
    c.settle();
    assert_eq!(c.answer(1, 50), DONE);
    let not_leader = Some(Err(Error::NotLeader { leader: None }));
    assert_eq!(c.answer(1, write), not_leader);
}

#[test]
fn a_node_whose_removal_may_not_be_committed_can_still_lead() {
    // Only node 1 holds its own removal. Nodes 3 and 4 need it: with node 2
    // down they are two of four, and its log is the longest.
    let mut c = Cluster::new(4);
    c.cut_off = BTreeSet::from([2, 3, 4]);
    c.ask(1, 50, MembershipChange::Remove(1));
    c.settle();
    c.act(1, |node, world| {
        node.on_message(
            world,
            3,
            AppendResponse {
                term: 2,
                success: false,
                index: 0,
            },
        );
    });
    assert_eq!(c.node(1).role(), Role::Follower);
    assert_eq!(
        c.answer(1, 50),
        Some(Err(Error::NotLeader { leader: None }))
    );
    c.cut_off = BTreeSet::from([2]);
    c.silence();
    c.time_out(3);
    c.settle();
    assert_eq!(c.node(3).role(), Role::Candidate, "node 1 has a longer log");
    // Node 1 wins with the votes of 3 and 4, not its own, commits its
    // removal and steps down.
    c.silence();
    c.time_out(1);
    c.settle();
    assert_eq!(c.node(1).role(), Role::Follower);
    c.elect(3);
    assert_eq!(c.members(3), (vec![2, 3, 4], vec![]));
}

#[test]
fn a_removed_candidate_does_not_count_its_own_vote() {
    let mut c = Cluster::new(4);
    c.cut_off = BTreeSet::from([2, 3, 4]);
    c.ask(1, 50, MembershipChange::Remove(1));
    c.settle();
    c.act(1, |node, world| {
        node.on_message(
            world,
            3,
            AppendResponse {
                term: 2,
                success: false,
                index: 0,
            },
        );
    });
    c.time_out(1);
    let term = c.node(1).term();
    c.act(1, |node, world| {
        node.on_message(
            world,
            3,
            Vote {
                term,
                granted: true,
            },
        )
    });
    assert_eq!(c.node(1).role(), Role::Candidate, "one vote of three");
    c.act(1, |node, world| {
        node.on_message(
            world,
            4,
            Vote {
                term,
                granted: true,
            },
        )
    });
    assert_eq!(c.node(1).role(), Role::Leader);
}

#[test]
fn one_change_at_a_time() {
    let mut c = Cluster::new(3);
    c.cut_off = BTreeSet::from([2, 3]);
    c.ask(1, 50, ADD_4);
    c.ask(1, 51, MembershipChange::Add(5));
    c.ask(1, 52, MembershipChange::Remove(4));
    assert_eq!(c.answer(1, 50), None);
    assert_eq!(c.answer(1, 51), BUSY);
    assert_eq!(c.answer(1, 52), BUSY);
    assert_eq!(
        c.members(1),
        (vec![1, 2, 3], vec![4]),
        "nothing else changed"
    );
}

/// Oracle 6 of milestone 5b, owned by the maintainer (ADR 2); do not weaken
/// it. Ongaro's correction of 2015.
#[test]
fn a_new_leader_refuses_changes_until_it_commits_an_entry_of_its_term() {
    let mut c = Cluster::new(4);
    c.cut_off = BTreeSet::from([4]);
    c.silence();
    c.time_out(2);
    // Deliver only the votes: node 2 leads, its empty entry is nowhere else.
    let requests = std::mem::take(&mut c.nodes.get_mut(&2).unwrap().1.sent);
    let term = c.node(2).term();
    assert_eq!(requests.len(), 3);
    for voter in [1, 3] {
        c.act(2, |node, world| {
            node.on_message(
                world,
                voter,
                Vote {
                    term,
                    granted: true,
                },
            );
        });
    }
    assert_eq!(c.node(2).role(), Role::Leader);
    for (request, change) in [
        (50, MembershipChange::Add(5)),
        (51, MembershipChange::Remove(4)),
    ] {
        c.ask(2, request, change);
        assert_eq!(c.answer(2, request), BUSY);
    }
    assert_eq!(c.members(2), (vec![1, 2, 3, 4], vec![]));
    // Its entry commits: the same change is accepted.
    c.settle();
    c.ask(2, 52, MembershipChange::Remove(4));
    c.settle();
    assert_eq!(c.answer(2, 52), DONE);
}

#[test]
fn the_cluster_stays_between_3_and_5_voters() {
    let mut c = Cluster::new(3);
    for node in 1..=3 {
        assert_eq!(c.change(1, MembershipChange::Remove(node)), REFUSED);
    }
    c.join(4);
    c.join(5);
    assert_eq!(c.change(1, ADD_4), DONE);
    // Node 5 is only a learner, but it will be the fifth voter.
    c.cut_off.insert(5);
    c.ask(1, 50, MembershipChange::Add(5));
    c.settle();
    assert_eq!(c.members(1), (vec![1, 2, 3, 4], vec![5]));
    assert_eq!(c.change(1, MembershipChange::Add(6)), REFUSED);
    c.cut_off.clear();
    c.beat(1);
    assert_eq!(c.members(1), (vec![1, 2, 3, 4, 5], vec![]));
    assert_eq!(c.change(1, MembershipChange::Add(6)), REFUSED);
    assert_eq!(c.members(1), (vec![1, 2, 3, 4, 5], vec![]));
}

#[test]
fn a_change_that_changes_nothing_is_refused() {
    let mut c = Cluster::new(4);
    assert_eq!(c.change(1, MembershipChange::Add(2)), REFUSED);
    assert_eq!(c.change(1, MembershipChange::Remove(5)), REFUSED);
}

#[test]
fn a_learner_that_never_catches_up_can_be_removed() {
    let mut c = Cluster::new(3);
    // Node 4 was never started.
    c.ask(1, 50, ADD_4);
    c.settle();
    assert_eq!(c.members(1), (vec![1, 2, 3], vec![4]));
    assert_eq!(c.change(1, MembershipChange::Remove(4)), DONE);
    assert_eq!(c.members(1), (vec![1, 2, 3], vec![]));
}

#[test]
fn removing_a_learner_answers_the_request_that_added_it() {
    let mut c = Cluster::new(3);
    c.ask(1, 50, ADD_4);
    c.settle();
    c.ask(1, 51, MembershipChange::Remove(4));
    c.settle();
    assert_eq!(c.answer(1, 50), REFUSED);
    assert_eq!(c.answer(1, 51), DONE);
}

#[test]
fn a_removed_node_comes_back_only_with_a_new_id() {
    let mut c = Cluster::new(4);
    for _ in 0..3 {
        c.put(1);
    }
    c.settle();
    assert_eq!(c.change(1, MembershipChange::Remove(4)), DONE);
    assert_eq!(c.change(1, ADD_4), REFUSED);
    c.join(5);
    assert_eq!(c.change(1, MembershipChange::Add(5)), DONE);
    c.beat(1);
    assert_eq!(c.members(5), (vec![1, 2, 3, 5], vec![]));
    assert_eq!(c.node(5).last_applied(), c.node(1).last_applied());
    // Every leader remembers, and so does a removed learner's id.
    c.ask(1, 50, MembershipChange::Add(7)); // Never started.
    c.settle();
    assert_eq!(c.change(1, MembershipChange::Remove(7)), DONE);
    c.elect(2);
    for id in [4, 6, 7] {
        assert_eq!(c.change(2, MembershipChange::Add(id)), REFUSED, "node {id}");
    }
}

#[test]
fn only_the_leader_changes_members() {
    let mut c = Cluster::new(3);
    let to_node_1 = Some(Err(Error::NotLeader { leader: Some(1) }));
    assert_eq!(c.change(2, ADD_4), to_node_1);
}

#[test]
fn a_new_leader_finishes_adding_a_learner() {
    let mut c = Cluster::new(3);
    c.join(4);
    c.cut_off.insert(4);
    c.ask(1, 50, ADD_4);
    c.settle();
    c.cut_off = BTreeSet::from([1]);
    c.elect(2);
    assert_eq!(c.members(2), (vec![1, 2, 3, 4], vec![]));
    c.beat(2);
    assert_eq!(c.members(4), (vec![1, 2, 3, 4], vec![]));
    // The old leader cannot say how the change ended.
    c.cut_off.clear();
    c.beat(1);
    c.beat(2);
    assert_eq!(
        c.answer(1, 50),
        Some(Err(Error::NotLeader { leader: None }))
    );
    assert_eq!(c.members(1), (vec![1, 2, 3, 4], vec![]));
}

#[test]
fn a_change_removed_from_the_log_brings_the_previous_members_back() {
    let mut c = Cluster::new(3);
    c.cut_off = BTreeSet::from([1]);
    c.ask(1, 50, ADD_4);
    assert_eq!(c.members(1), (vec![1, 2, 3], vec![4]), "used at once");
    c.settle();
    c.elect(2);
    c.put(2);
    c.settle();
    // The new leader's entries replace the change on node 1.
    c.cut_off.clear();
    c.beat(1);
    c.beat(2);
    assert_eq!(c.members(1), (vec![1, 2, 3], vec![]));
    assert_eq!(c.node(1).last_applied(), c.node(2).last_applied());
    let not_leader = Some(Err(Error::NotLeader { leader: None }));
    assert_eq!(c.answer(1, 50), not_leader);
}

fn append(term: u64, prev: u64, prev_term: u64, entries: Vec<Entry>, commit: u64) -> RaftMessage {
    AppendEntries {
        term,
        prev_index: prev,
        prev_term,
        entries,
        commit,
    }
}

#[test]
fn members_survive_a_power_loss_and_a_removed_entry() {
    let mut disk = MemDisk::new();
    let mut world = World::of(2);
    let four = Configuration::of_voters(1..=4);
    let mut node = RaftNode::bootstrap(&mut disk, 1..=3).unwrap();
    node.on_start(&mut world);
    node.on_message(
        &mut world,
        1,
        append(
            1,
            0,
            0,
            vec![Entry::empty(1), Entry::configuration(1, four)],
            0,
        ),
    );
    drop(node);
    disk.crash(|_| 0);
    // Bootstrapping a disk already in use changes nothing.
    let mut node = RaftNode::bootstrap(&mut disk, 1..=3).unwrap();
    assert_eq!(lists(node.configuration()), (vec![1, 2, 3, 4], vec![]));
    node.on_start(&mut world);
    node.on_message(&mut world, 3, append(2, 1, 1, vec![Entry::empty(2)], 0));
    assert_eq!(lists(node.configuration()), (vec![1, 2, 3], vec![]));
    drop(node);
    disk.crash(|_| 0);
    let node = RaftNode::open(&mut disk).unwrap();
    assert_eq!(lists(node.configuration()), (vec![1, 2, 3], vec![]));
}

#[test]
fn a_snapshot_carries_the_members() {
    let mut c = Cluster::new(3);
    c.join(4);
    assert_eq!(c.change(1, ADD_4), DONE);
    // Node 5 joins only after the entries it needs were cut from the log.
    while c.node(1).snapshot_index() < SNAPSHOT_INTERVAL {
        c.put(1);
        c.settle();
    }
    c.join(5);
    assert_eq!(c.change(1, MembershipChange::Add(5)), DONE);
    c.beat(1);
    assert_eq!(c.node(5).snapshot_index(), SNAPSHOT_INTERVAL, "installed");
    // The simulator can check the members only in snapshots nodes report.
    for (id, (_, world)) in &c.nodes {
        assert_eq!(world.snapshots, [SNAPSHOT_INTERVAL], "node {id}");
        assert_eq!(world.saved, world.snapshots, "node {id}");
    }
    assert_eq!(c.members(5), (vec![1, 2, 3, 4, 5], vec![]));
    assert_eq!(c.node(5).last_applied(), c.node(1).last_applied());
}

#[test]
fn a_snapshot_holds_the_members_as_of_its_last_entry() {
    // The log goes past the snapshot, with a later change of members.
    let three = Configuration::of_voters(1..=3);
    let four = Configuration::of_voters(1..=4);
    let snapshot = |index, term, configuration: &Configuration| Snapshot {
        index,
        term,
        data: Vec::new(),
        sessions: Vec::new(),
        configuration: configuration.clone(),
    };
    let mut disk = MemDisk::new();
    let mut state = DurableState::open(&mut disk).unwrap();
    state.initialize(three.clone()).unwrap();
    let entries = [
        Entry::empty(1),
        Entry::configuration(1, four.clone()),
        Entry::empty(1),
    ];
    state.replace_from(None, &entries).unwrap();
    assert_eq!(state.configuration_at(1), &three);
    assert_eq!(state.configuration_at(2), &four);
    state.save_snapshot(snapshot(1, 1, &three)).unwrap();
    drop(state);
    let mut state = DurableState::open(&mut disk).unwrap();
    assert_eq!(
        (state.configuration(), state.configuration_index()),
        (&four, 2)
    );
    assert_eq!(state.configuration_at(1), &three);
    // Without the later entry, the snapshot's members are back.
    state.replace_from(Some(2), &[Entry::empty(2)]).unwrap();
    assert_eq!(
        (state.configuration(), state.configuration_index()),
        (&three, 1)
    );
    // A snapshot that replaces the whole log brings its own.
    state.save_snapshot(snapshot(9, 3, &four)).unwrap();
    drop(state);
    let state = DurableState::open(&mut disk).unwrap();
    assert_eq!(
        (state.configuration(), state.configuration_index()),
        (&four, 9)
    );
}

#[test]
fn a_node_that_hears_from_its_leader_ignores_requests_for_votes() {
    let request = RequestVote {
        term: 9,
        last_log_index: 99,
        last_log_term: 9,
    };
    let mut c = Cluster::new(3);
    // Node 4, removed or never a member, asks everyone, the leader included.
    let heard_at = c.nodes[&2].1.now;
    for (id, later) in [(1, 10_000), (2, 0), (2, 149)] {
        c.act(id, |node, world| {
            world.now = heard_at + later;
            node.on_message(world, 4, request.clone());
            assert_eq!(world.sent, [], "node {id}, {later} ms later: no answer");
        });
        assert_eq!(c.node(id).term(), 1, "node {id}, {later} ms later");
    }
    assert_eq!(c.node(1).role(), Role::Leader);
    // After the shortest election timeout, a request counts again.
    c.act(2, |node, world| {
        world.now = heard_at + 150;
        node.on_message(world, 4, request.clone());
        assert_eq!(
            world.sent,
            [(
                4,
                Vote {
                    term: 9,
                    granted: true
                }
            )]
        );
    });
}

#[test]
fn every_message_of_a_leader_counts_as_hearing_from_it() {
    let request = RequestVote {
        term: 9,
        last_log_index: 99,
        last_log_term: 9,
    };
    let snapshot = Snapshot {
        index: 5,
        term: 1,
        data: Vec::new(),
        sessions: Vec::new(),
        configuration: Configuration::of_voters(1..=3),
    };
    for message in [
        append(1, 0, 0, Vec::new(), 0),
        RaftMessage::InstallSnapshot { term: 1, snapshot },
        RaftMessage::ReadHeartbeat { term: 1, round: 1 },
    ] {
        let mut node = RaftNode::bootstrap(MemDisk::new(), 1..=3).unwrap();
        let mut world = World::of(2);
        node.on_start(&mut world);
        world.now = 500;
        node.on_message(&mut world, 1, message.clone());
        world.now = 600;
        node.on_message(&mut world, 3, request.clone());
        assert_eq!(node.term(), 1, "after {message:?}");
    }
}

#[test]
fn a_late_answer_of_a_removed_node_is_ignored() {
    let mut c = Cluster::new(4);
    assert_eq!(c.change(1, MembershipChange::Remove(4)), DONE);
    c.act(1, |node, world| {
        for success in [true, false] {
            node.on_message(
                world,
                4,
                AppendResponse {
                    term: 1,
                    success,
                    index: 1,
                },
            );
        }
        node.on_message(
            world,
            4,
            RaftMessage::ReadHeartbeatResponse { term: 1, round: 1 },
        );
        assert_eq!(world.sent, []);
    });
}

#[test]
fn a_leader_that_leaves_four_voters_needs_three_of_them() {
    let mut c = Cluster::new(5);
    // Nodes 2 and 3 are two of the four voters left: with the leader they
    // would be a majority of five.
    c.cut_off = BTreeSet::from([4, 5]);
    c.ask(1, 50, MembershipChange::Remove(1));
    c.settle();
    assert_eq!(c.answer(1, 50), None);
    c.cut_off = BTreeSet::from([5]);
    c.beat(1);
    assert_eq!(c.answer(1, 50), DONE);
}

#[test]
fn a_snapshot_leaves_out_a_later_change_of_members() {
    let mut disk = MemDisk::new();
    let mut world = World::of(2);
    let mut node = RaftNode::bootstrap(&mut disk, 1..=3).unwrap();
    node.on_start(&mut world);
    let mut entries = vec![Entry::empty(1); SNAPSHOT_INTERVAL as usize];
    entries.push(Entry::configuration(1, Configuration::of_voters(1..=4)));
    // Everything but the change is committed.
    node.on_message(&mut world, 1, append(1, 0, 0, entries, SNAPSHOT_INTERVAL));
    assert_eq!(node.snapshot_index(), SNAPSHOT_INTERVAL);
    drop(node);
    let state = DurableState::open(&mut disk).unwrap();
    let saved = &state.snapshot().expect("a snapshot").configuration;
    assert_eq!(lists(saved), (vec![1, 2, 3], vec![]));
    assert_eq!(lists(state.configuration()), (vec![1, 2, 3, 4], vec![]));
}

#[test]
fn bootstrapping_a_disk_with_entries_but_no_members_changes_nothing() {
    let mut disk = MemDisk::new();
    let mut state = DurableState::open(&mut disk).unwrap();
    state.replace_from(None, &[Entry::empty(1)]).unwrap();
    drop(state);
    for _ in 0..2 {
        let node = RaftNode::bootstrap(&mut disk, 1..=3).unwrap();
        assert_eq!(lists(node.configuration()), (vec![], vec![]));
        assert_eq!(node.log_len(), 1);
    }
}

#[test]
fn a_node_that_does_not_know_the_members_takes_no_snapshot() {
    // The initial members are not in the log: a node that joins knows none
    // until it holds an entry that sets them.
    let mut disk = MemDisk::new();
    let mut world = World::of(4);
    let mut node = RaftNode::open(&mut disk).unwrap();
    node.on_start(&mut world);
    let learner = Configuration {
        voters: BTreeSet::from([1, 2, 3]),
        learners: BTreeSet::from([4]),
        highest_id: 4,
    };
    let mut entries = vec![Entry::empty(1); SNAPSHOT_INTERVAL as usize];
    entries.push(Entry::configuration(1, learner));
    entries.extend(vec![Entry::empty(1); SNAPSHOT_INTERVAL as usize]);
    node.on_message(&mut world, 1, append(1, 0, 0, entries, SNAPSHOT_INTERVAL));
    assert_eq!(node.last_applied(), SNAPSHOT_INTERVAL);
    assert_eq!(node.snapshot_index(), 0, "it would hold no members");
    // The next one has them.
    let last = 2 * SNAPSHOT_INTERVAL;
    node.on_message(&mut world, 1, append(1, last, 1, Vec::new(), last));
    assert_eq!(node.snapshot_index(), last);
    drop(node);
    let state = DurableState::open(&mut disk).unwrap();
    let saved = &state.snapshot().expect("a snapshot").configuration;
    assert_eq!(lists(saved), (vec![1, 2, 3], vec![4]));
}

#[test]
fn a_new_leader_promotes_no_learner_until_it_commits_an_entry_of_its_term() {
    let mut c = Cluster::new(3);
    c.join(4);
    c.cut_off.insert(4);
    c.ask(1, 50, ADD_4);
    c.settle();
    // The learner entry is committed, and node 2 knows it.
    c.beat(1);
    c.silence();
    c.time_out(2);
    c.act(2, |_, world| world.sent.clear());
    let term = c.node(2).term();
    c.act(2, |node, world| {
        node.on_message(
            world,
            1,
            Vote {
                term,
                granted: true,
            },
        );
    });
    assert_eq!(c.node(2).role(), Role::Leader);
    // The learner is the first to answer, and holds the whole log.
    let index = c.node(2).log_len() as u64;
    let answer = |index| AppendResponse {
        term,
        success: true,
        index,
    };
    c.act(2, |node, world| node.on_message(world, 4, answer(index)));
    assert_eq!(c.members(2), (vec![1, 2, 3], vec![4]), "too early");
    c.act(2, |node, world| node.on_message(world, 1, answer(index)));
    assert_eq!(c.members(2), (vec![1, 2, 3, 4], vec![]));
}

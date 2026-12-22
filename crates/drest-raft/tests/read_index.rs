//! Scripted ReadIndex scenarios (milestone 5a, part 3) that random runs
//! reach too rarely to be relied on: each drives one node by hand through
//! a fake context and checks one rule of reads.

use drest_core::{
    Applied, Command, Context, Error, Node, NodeId, RequestId, Response, Role, Session, TimerId,
};
use drest_raft::RaftMessage::{
    self, AppendEntries, AppendResponse, ReadHeartbeat, ReadHeartbeatResponse, Vote,
};
use drest_raft::RaftNode;
use drest_storage::MemDisk;

/// A context that records everything a node does.
struct Fake {
    id: NodeId,
    nodes: Vec<NodeId>,
    sent: Vec<(NodeId, RaftMessage)>,
    timers: Vec<TimerId>,
    roles: Vec<(Role, u64)>,
    applied: Vec<Applied>,
    responses: Vec<(RequestId, Result<Response, Error>)>,
}

impl Fake {
    fn new(nodes: usize) -> Self {
        Self {
            id: 1,
            nodes: (1..=nodes as NodeId).collect(),
            sent: Vec::new(),
            timers: Vec::new(),
            roles: Vec::new(),
            applied: Vec::new(),
            responses: Vec::new(),
        }
    }

    fn last_timer(&self) -> TimerId {
        *self.timers.last().expect("a timer was set")
    }

    fn role(&self) -> Role {
        self.roles.last().expect("a role was reported").0
    }

    fn applied_indices(&self) -> Vec<u64> {
        self.applied.iter().map(|a| a.index).collect()
    }
}

impl Context<RaftMessage> for Fake {
    fn id(&self) -> NodeId {
        self.id
    }
    fn nodes(&self) -> &[NodeId] {
        &self.nodes
    }
    fn now(&self) -> u64 {
        0
    }
    fn send(&mut self, to: NodeId, message: RaftMessage) {
        self.sent.push((to, message));
    }
    fn set_timer(&mut self, _delay: u64, timer: TimerId) {
        self.timers.push(timer);
    }
    fn respond(&mut self, request: RequestId, result: Result<Response, Error>) {
        self.responses.push((request, result));
    }
    fn random(&mut self) -> u64 {
        0
    }
    fn role_changed(&mut self, role: Role, term: u64) {
        self.roles.push((role, term));
    }
    fn applied(&mut self, entry: Applied) {
        self.applied.push(entry);
    }
}

fn get(seq: u64) -> (Session, Command) {
    (
        Session { client: 1, seq },
        Command::Get { key: b"k".to_vec() },
    )
}

/// Node 1 of 3, leader of term 1 with its empty entry committed.
fn leader() -> (RaftNode<MemDisk>, Fake) {
    let mut node = RaftNode::bootstrap(MemDisk::new(), 1..=3).unwrap();
    let mut ctx = Fake::new(3);
    node.on_start(&mut ctx);
    let timer = ctx.last_timer();
    node.on_timer(&mut ctx, timer);
    node.on_message(
        &mut ctx,
        2,
        Vote {
            term: 1,
            granted: true,
        },
    );
    assert_eq!(ctx.role(), Role::Leader);
    node.on_message(
        &mut ctx,
        2,
        AppendResponse {
            term: 1,
            success: true,
            index: 1,
        },
    );
    assert_eq!(ctx.applied_indices(), [1]);
    ctx.sent.clear();
    (node, ctx)
}

/// The rounds of read heartbeats sent to node 2.
fn rounds_to_2(ctx: &Fake) -> Vec<(u64, u64)> {
    ctx.sent
        .iter()
        .filter_map(|(to, message)| match message {
            ReadHeartbeat { term, round } if *to == 2 => Some((*term, *round)),
            _ => None,
        })
        .collect()
}

#[test]
fn a_read_waits_for_a_majority_to_confirm_the_leader() {
    let (mut node, mut ctx) = leader();
    let (session, command) = get(1);
    node.on_request(&mut ctx, 7, session, command);
    let rounds = rounds_to_2(&ctx);
    assert_eq!(rounds.len(), 1, "one round of read heartbeats");
    let (term, round) = rounds[0];
    assert_eq!(ctx.responses, [], "no answer before the round is confirmed");
    node.on_message(&mut ctx, 2, ReadHeartbeatResponse { term, round });
    assert_eq!(ctx.responses, [(7, Ok(Response::Value(None)))]);
    // The read added nothing to the log.
    assert!(ctx.sent.iter().all(|(_, m)| !matches!(
        m,
        AppendEntries { entries, .. } if !entries.is_empty()
    )));
}

#[test]
fn an_answer_to_an_earlier_round_does_not_confirm_a_later_read() {
    let (mut node, mut ctx) = leader();
    let (session, command) = get(1);
    node.on_request(&mut ctx, 7, session, command);
    let (term, first) = rounds_to_2(&ctx)[0];
    let (session, command) = get(2);
    node.on_request(&mut ctx, 8, session, command);
    let (_, second) = rounds_to_2(&ctx)[1];
    assert!(second > first);
    // Node 2 answers the first round only: the second read may have
    // arrived after a new leader was elected.
    node.on_message(&mut ctx, 2, ReadHeartbeatResponse { term, round: first });
    assert_eq!(ctx.responses, [(7, Ok(Response::Value(None)))]);
    node.on_message(
        &mut ctx,
        3,
        ReadHeartbeatResponse {
            term,
            round: second,
        },
    );
    assert_eq!(ctx.responses.len(), 2);
    assert_eq!(ctx.responses[1].0, 8);
}

#[test]
fn an_answer_from_an_older_term_does_not_confirm_a_read() {
    let (mut node, mut ctx) = leader();
    // Make node 1 leader of term 3 instead.
    node.on_message(
        &mut ctx,
        2,
        AppendEntries {
            term: 2,
            prev_index: 1,
            prev_term: 1,
            entries: Vec::new(),
            commit: 1,
        },
    );
    let timer = ctx.last_timer();
    node.on_timer(&mut ctx, timer);
    node.on_message(
        &mut ctx,
        3,
        Vote {
            term: 3,
            granted: true,
        },
    );
    node.on_message(
        &mut ctx,
        3,
        AppendResponse {
            term: 3,
            success: true,
            index: 2,
        },
    );
    assert_eq!(ctx.role(), Role::Leader);
    ctx.sent.clear();
    let (session, command) = get(1);
    node.on_request(&mut ctx, 7, session, command);
    let (_, round) = rounds_to_2(&ctx)[0];
    node.on_message(
        &mut ctx,
        2,
        ReadHeartbeatResponse {
            term: 2,
            round: round + 100,
        },
    );
    assert_eq!(
        ctx.responses,
        [],
        "an answer of term 2 proves nothing in term 3"
    );
    node.on_message(&mut ctx, 2, ReadHeartbeatResponse { term: 3, round });
    assert_eq!(ctx.responses, [(7, Ok(Response::Value(None)))]);
}

#[test]
fn a_leader_that_steps_down_answers_its_reads_not_leader() {
    let (mut node, mut ctx) = leader();
    let (session, command) = get(1);
    node.on_request(&mut ctx, 7, session, command);
    node.on_message(
        &mut ctx,
        3,
        AppendEntries {
            term: 2,
            prev_index: 1,
            prev_term: 1,
            entries: Vec::new(),
            commit: 1,
        },
    );
    assert_eq!(ctx.role(), Role::Follower);
    assert_eq!(
        ctx.responses,
        [(7, Err(Error::NotLeader { leader: Some(3) }))]
    );
}

#[test]
fn a_read_heartbeat_of_an_older_term_changes_nothing() {
    let (mut node, mut ctx) = leader();
    // Node 3 leads term 2; node 2 still thinks it leads term 1.
    node.on_message(
        &mut ctx,
        3,
        AppendEntries {
            term: 2,
            prev_index: 1,
            prev_term: 1,
            entries: Vec::new(),
            commit: 1,
        },
    );
    let roles = ctx.roles.len();
    ctx.sent.clear();
    node.on_message(&mut ctx, 2, ReadHeartbeat { term: 1, round: 4 });
    assert_eq!(ctx.roles.len(), roles, "no change of role");
    assert_eq!(
        ctx.sent,
        [(2, ReadHeartbeatResponse { term: 2, round: 0 })],
        "the answer carries the newer term and confirms no round"
    );
    let (session, command) = get(1);
    node.on_request(&mut ctx, 9, session, command);
    assert_eq!(
        ctx.responses,
        [(9, Err(Error::NotLeader { leader: Some(3) }))],
        "node 3 is still the leader it knows"
    );
}

/// Node 1 of 3, freshly opened, leader of `term` with its empty entry
/// committed: its rounds start again from 1.
fn leader_in(term: u64) -> (RaftNode<MemDisk>, Fake) {
    let mut node = RaftNode::bootstrap(MemDisk::new(), 1..=3).unwrap();
    let mut ctx = Fake::new(3);
    node.on_start(&mut ctx);
    node.on_message(
        &mut ctx,
        2,
        AppendEntries {
            term: term - 1,
            prev_index: 0,
            prev_term: 0,
            entries: Vec::new(),
            commit: 0,
        },
    );
    let timer = ctx.last_timer();
    node.on_timer(&mut ctx, timer);
    node.on_message(
        &mut ctx,
        3,
        Vote {
            term,
            granted: true,
        },
    );
    node.on_message(
        &mut ctx,
        3,
        AppendResponse {
            term,
            success: true,
            index: 1,
        },
    );
    assert_eq!(ctx.role(), Role::Leader);
    assert_eq!(ctx.roles.last(), Some(&(Role::Leader, term)));
    ctx.sent.clear();
    (node, ctx)
}

#[test]
fn an_answer_to_a_round_from_before_a_restart_confirms_nothing() {
    // A follower in term 3 gets a delayed heartbeat that node 1 sent in
    // term 1, before it crashed.
    let mut follower = RaftNode::bootstrap(MemDisk::new(), 1..=3).unwrap();
    let mut follower_ctx = Fake::new(3);
    follower_ctx.id = 2;
    follower.on_start(&mut follower_ctx);
    follower.on_message(
        &mut follower_ctx,
        3,
        AppendEntries {
            term: 3,
            prev_index: 0,
            prev_term: 0,
            entries: Vec::new(),
            commit: 0,
        },
    );
    follower.on_message(&mut follower_ctx, 1, ReadHeartbeat { term: 1, round: 5 });
    let (_, answer) = follower_ctx.sent.pop().expect("an answer");
    // Node 1 restarted, leads term 3, and has its own round 1 out.
    let (mut node, mut ctx) = leader_in(3);
    let (session, command) = get(1);
    node.on_request(&mut ctx, 7, session, command);
    assert_eq!(rounds_to_2(&ctx), [(3, 1)]);
    node.on_message(&mut ctx, 2, answer);
    assert_eq!(ctx.responses, [], "the old answer must not confirm round 1");
    node.on_message(&mut ctx, 2, ReadHeartbeatResponse { term: 3, round: 1 });
    assert_eq!(ctx.responses, [(7, Ok(Response::Value(None)))]);
}

#[test]
fn a_lost_round_is_sent_again_with_the_next_heartbeat() {
    let (mut node, mut ctx) = leader();
    let (session, command) = get(1);
    node.on_request(&mut ctx, 7, session, command);
    let (term, round) = rounds_to_2(&ctx)[0];
    ctx.sent.clear(); // The round is lost.
    let timer = ctx.last_timer();
    node.on_timer(&mut ctx, timer);
    assert_eq!(rounds_to_2(&ctx), [(term, round)]);
    node.on_message(&mut ctx, 2, ReadHeartbeatResponse { term, round });
    assert_eq!(ctx.responses, [(7, Ok(Response::Value(None)))]);
    // With no read waiting, heartbeats carry no read round.
    ctx.sent.clear();
    let timer = ctx.last_timer();
    node.on_timer(&mut ctx, timer);
    assert_eq!(rounds_to_2(&ctx), []);
}

#[test]
fn an_invalid_read_is_answered_at_once() {
    let (mut node, mut ctx) = leader();
    node.on_request(
        &mut ctx,
        7,
        Session { client: 1, seq: 1 },
        Command::Get { key: Vec::new() },
    );
    assert_eq!(ctx.responses, [(7, Err(Error::EmptyKey))]);
    assert_eq!(rounds_to_2(&ctx), []);
}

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
    let mut node = RaftNode::open(MemDisk::new()).unwrap();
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
        [(2, ReadHeartbeatResponse { term: 2, round: 4 })],
        "the answer carries the newer term"
    );
    let (session, command) = get(1);
    node.on_request(&mut ctx, 9, session, command);
    assert_eq!(
        ctx.responses,
        [(9, Err(Error::NotLeader { leader: Some(3) }))],
        "node 3 is still the leader it knows"
    );
}

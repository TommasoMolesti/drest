//! Scripted Raft scenarios that random runs reach too rarely to be relied
//! on: each drives one node by hand through a fake context and checks one
//! rule of the paper.

use drest_core::{
    Applied, Command, Context, Error, Node, NodeId, RequestId, Response, Role, Session, TimerId,
};
use drest_raft::RaftMessage::{self, AppendEntries, AppendResponse, RequestVote, Vote};
use drest_raft::RaftNode;
use drest_raft::log::Entry;
use drest_storage::MemDisk;

/// A context that records everything a node does.
struct Fake {
    id: NodeId,
    nodes: Vec<NodeId>,
    now: u64,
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
            now: 0,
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
        self.now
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

fn put(seq: u64) -> (Session, Command) {
    (
        Session { client: 1, seq },
        Command::Put {
            key: b"k".to_vec(),
            value: seq.to_string().into_bytes(),
        },
    )
}

fn entry(term: u64, seq: u64) -> Entry {
    let (session, command) = put(seq);
    Entry::operation(term, session, command)
}

fn started(nodes: usize) -> (RaftNode<MemDisk>, Fake) {
    let mut node = RaftNode::bootstrap(MemDisk::new(), 1..=nodes as NodeId).unwrap();
    let mut ctx = Fake::new(nodes);
    node.on_start(&mut ctx);
    (node, ctx)
}

/// Makes `node` a follower of node 2 in `term` holding `entries`.
fn follow(node: &mut RaftNode<MemDisk>, ctx: &mut Fake, term: u64, entries: Vec<Entry>) {
    node.on_message(
        ctx,
        2,
        AppendEntries {
            term,
            prev_index: 0,
            prev_term: 0,
            entries,
            commit: 0,
        },
    );
}

#[test]
fn a_vote_from_an_earlier_term_does_not_count() {
    let (mut node, mut ctx) = started(3);
    // Two elections time out: the node is a candidate in term 2.
    let timer = ctx.last_timer();
    node.on_timer(&mut ctx, timer);
    let timer = ctx.last_timer();
    node.on_timer(&mut ctx, timer);
    assert_eq!((node.role(), node.term()), (Role::Candidate, 2));
    // A vote granted for term 1 arrives late.
    node.on_message(
        &mut ctx,
        2,
        Vote {
            term: 1,
            granted: true,
        },
    );
    assert_eq!(node.role(), Role::Candidate);
    // A vote for term 2 makes a majority.
    node.on_message(
        &mut ctx,
        2,
        Vote {
            term: 2,
            granted: true,
        },
    );
    assert_eq!(node.role(), Role::Leader);
}

#[test]
fn a_node_votes_once_per_term_and_only_for_an_up_to_date_log() {
    let (mut node, mut ctx) = started(3);
    follow(&mut node, &mut ctx, 2, vec![entry(1, 1), entry(2, 2)]);
    // Long enough after hearing from the leader to answer requests for votes.
    ctx.now = 150;
    let mut ask = |node: &mut RaftNode<MemDisk>, from, term, index, last_term| {
        node.on_message(
            &mut ctx,
            from,
            RequestVote {
                term,
                last_log_index: index,
                last_log_term: last_term,
            },
        );
        match ctx.sent.last() {
            Some((to, Vote { granted, .. })) if *to == from => *granted,
            other => panic!("expected a vote to {from}, got {other:?}"),
        }
    };
    assert!(!ask(&mut node, 3, 3, 5, 1), "older last term");
    assert!(!ask(&mut node, 3, 3, 1, 2), "same last term, shorter log");
    assert!(ask(&mut node, 3, 3, 2, 2), "same log");
    assert!(
        ask(&mut node, 3, 3, 2, 2),
        "the same candidate may ask again"
    );
    assert!(!ask(&mut node, 2, 3, 9, 9), "a second candidate in term 3");
    assert!(ask(&mut node, 2, 4, 9, 9), "a new term frees the vote");
}

#[test]
fn a_vote_survives_a_power_loss() {
    let mut disk = MemDisk::new();
    let mut ctx = Fake::new(3);
    let mut node = RaftNode::bootstrap(&mut disk, 1..=3).unwrap();
    node.on_start(&mut ctx);
    node.on_message(
        &mut ctx,
        2,
        RequestVote {
            term: 1,
            last_log_index: 0,
            last_log_term: 0,
        },
    );
    drop(node);
    disk.crash(|_| 0);
    let mut node = RaftNode::bootstrap(&mut disk, 1..=3).unwrap();
    node.on_start(&mut ctx);
    assert_eq!(node.term(), 1);
    node.on_message(
        &mut ctx,
        3,
        RequestVote {
            term: 1,
            last_log_index: 0,
            last_log_term: 0,
        },
    );
    assert!(matches!(
        ctx.sent.last(),
        Some((3, Vote { granted: false, .. }))
    ));
}

#[test]
fn a_follower_commits_only_entries_it_got_from_the_leader() {
    let (mut node, mut ctx) = started(3);
    // A leader of term 1 left entries 1 to 3 here, uncommitted.
    follow(
        &mut node,
        &mut ctx,
        1,
        vec![entry(1, 1), entry(1, 2), entry(1, 3)],
    );
    // The leader of term 2 committed up to index 3 with entries of its own,
    // and checks that entry 1 matches before sending them.
    node.on_message(
        &mut ctx,
        3,
        AppendEntries {
            term: 2,
            prev_index: 1,
            prev_term: 1,
            entries: vec![],
            commit: 3,
        },
    );
    assert_eq!(
        ctx.applied_indices(),
        [1],
        "entries 2 and 3 may be replaced"
    );
    node.on_message(
        &mut ctx,
        3,
        AppendEntries {
            term: 2,
            prev_index: 1,
            prev_term: 1,
            entries: vec![entry(2, 4), entry(2, 5)],
            commit: 3,
        },
    );
    assert_eq!(ctx.applied_indices(), [1, 2, 3]);
    assert_eq!(ctx.applied[1].term, 2);
    assert_eq!(ctx.applied[2].operation, Some(put(5)));
}

#[test]
fn a_leader_commits_earlier_terms_only_with_an_entry_of_its_own() {
    let (mut node, mut ctx) = started(3);
    // Entries of term 1 that never committed.
    follow(&mut node, &mut ctx, 1, vec![entry(1, 1), entry(1, 2)]);
    // The node is elected in term 2 and appends its empty entry at 3.
    let timer = ctx.last_timer();
    node.on_timer(&mut ctx, timer);
    node.on_message(
        &mut ctx,
        2,
        Vote {
            term: 2,
            granted: true,
        },
    );
    assert_eq!((ctx.role(), node.term()), (Role::Leader, 2));
    // Node 2 holds entries 1 and 2 only: a majority, but of term 1.
    node.on_message(
        &mut ctx,
        2,
        AppendResponse {
            term: 2,
            success: true,
            index: 2,
        },
    );
    assert_eq!(ctx.applied_indices(), Vec::<u64>::new());
    // Once node 2 holds entry 3, everything commits.
    node.on_message(
        &mut ctx,
        2,
        AppendResponse {
            term: 2,
            success: true,
            index: 3,
        },
    );
    assert_eq!(ctx.applied_indices(), [1, 2, 3]);
}

#[test]
fn a_retried_operation_is_applied_once_and_answered_from_its_session() {
    let (mut node, mut ctx) = started(3);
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
    let (session, command) = put(1);
    node.on_request(&mut ctx, 10, session, command.clone());
    // The client times out and sends it again before it commits.
    node.on_request(&mut ctx, 11, session, command.clone());
    node.on_message(
        &mut ctx,
        2,
        AppendResponse {
            term: 1,
            success: true,
            index: 2,
        },
    );
    assert_eq!(
        ctx.responses,
        [(10, Ok(Response::Ok)), (11, Ok(Response::Ok))]
    );
    // A third copy after the commit is answered without a new entry.
    node.on_request(&mut ctx, 12, session, command);
    assert_eq!(ctx.responses.last(), Some(&(12, Ok(Response::Ok))));
    assert_eq!(node.last_applied(), 2);
    assert_eq!(ctx.applied.iter().filter(|a| a.effective).count(), 1);
}

#[test]
fn a_follower_sends_clients_to_the_leader() {
    let (mut node, mut ctx) = started(3);
    let (session, command) = put(1);
    node.on_request(&mut ctx, 1, session, command.clone());
    follow(&mut node, &mut ctx, 1, vec![]);
    node.on_request(&mut ctx, 2, session, command);
    assert_eq!(
        ctx.responses,
        [
            (1, Err(Error::NotLeader { leader: None })),
            (2, Err(Error::NotLeader { leader: Some(2) })),
        ]
    );
}

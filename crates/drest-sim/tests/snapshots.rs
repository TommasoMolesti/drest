//! Oracle 4 of milestone 5a: snapshots happen and are used. Nodes take
//! snapshots, followers install the leader's, nodes restart from their own,
//! and logs stay short.
//!
//! These tests are owned by the maintainer (ADR 2); do not weaken them.

use std::cell::Cell;
use std::rc::Rc;

use drest_core::{Command, Context, Node, NodeId, RequestId, Session, TimerId};
use drest_raft::{RaftMessage, RaftNode};
use drest_sim::{Config, SimDisk, run, run_raft};

#[test]
fn snapshots_are_taken_installed_and_loaded() {
    let (mut taken, mut runs_installing, mut runs_loading) = (0, 0, 0);
    for seed in 0..1000 {
        let report = run_raft(&Config::new(seed));
        assert_eq!(report.violations, [], "seed {seed}");
        let stats = &report.stats;
        taken += stats.snapshots_taken;
        if stats.snapshots_installed > 0 {
            runs_installing += 1;
        }
        if stats.starts_from_snapshot > 0 {
            runs_loading += 1;
        }
    }
    println!(
        "seeds 0-999: {taken} snapshots taken; a follower installed one in {runs_installing} runs, \
         a node restarted from one in {runs_loading} runs"
    );
    assert!(taken > 0);
    assert!(
        runs_installing >= 100,
        "{runs_installing} runs installed a snapshot"
    );
    assert!(
        runs_loading >= 100,
        "{runs_loading} runs restarted from a snapshot"
    );
}

/// A Raft node that records the longest log it ever held.
struct Measured {
    node: RaftNode<SimDisk>,
    longest: Rc<Cell<usize>>,
}

impl Measured {
    fn note(&self) {
        self.longest
            .set(self.longest.get().max(self.node.log_len()));
    }
}

impl Node for Measured {
    type Message = RaftMessage;

    fn on_start<C: Context<RaftMessage>>(&mut self, ctx: &mut C) {
        self.node.on_start(ctx);
        self.note();
    }

    fn on_message<C: Context<RaftMessage>>(
        &mut self,
        ctx: &mut C,
        from: NodeId,
        message: RaftMessage,
    ) {
        self.node.on_message(ctx, from, message);
        self.note();
    }

    fn on_timer<C: Context<RaftMessage>>(&mut self, ctx: &mut C, timer: TimerId) {
        self.node.on_timer(ctx, timer);
        self.note();
    }

    fn on_request<C: Context<RaftMessage>>(
        &mut self,
        ctx: &mut C,
        request: RequestId,
        session: Session,
        command: Command,
    ) {
        self.node.on_request(ctx, request, session, command);
        self.note();
    }
}

#[test]
fn without_faults_no_log_holds_more_than_300_entries() {
    let mut longest_seen = 0;
    for nodes in [3, 5] {
        for seed in 0..200 {
            let mut config = Config::new(seed).without_faults();
            config.nodes = nodes;
            let longest = Rc::new(Cell::new(0));
            let report = run(&config, |_, disk| Measured {
                node: RaftNode::bootstrap(disk, 1..=nodes).unwrap(),
                longest: Rc::clone(&longest),
            });
            assert_eq!(report.violations, [], "{nodes} nodes, seed {seed}");
            assert!(
                report.stats.snapshots_taken > 0,
                "{nodes} nodes, seed {seed}"
            );
            assert!(
                longest.get() <= 300,
                "{nodes} nodes, seed {seed}: a log held {} entries",
                longest.get()
            );
            longest_seen = longest_seen.max(longest.get());
        }
    }
    println!("faults off: the longest log held {longest_seen} entries");
}

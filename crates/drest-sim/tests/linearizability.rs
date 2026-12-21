//! Oracles 1 and 2 of milestone 5a: the linearizability checker runs on
//! every simulation, is at least as strict as the lost-write check, and
//! finds what that check misses.
//!
//! The rest of oracle 1, no violation with Raft for seeds 0 to 999 on 3 and
//! 5 nodes and with a 20 ms client timeout, is asserted by `tests/raft.rs`:
//! its runs report every violation, linearizability included. The
//! checker's unit tests with hand-written histories are in
//! `src/linearizability.rs`.
//!
//! These tests are owned by the maintainer (ADR 2); do not weaken them.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use drest_core::{Command, Context, Node, NodeId, RequestId, Response, Session, TimerId};
use drest_sim::{Config, run, run_naive};

const LOST_WRITE: &str = "lost write:";
const NOT_LINEARIZABLE: &str = "not linearizable:";

#[test]
fn every_lost_write_of_naive_replication_is_also_not_linearizable() {
    let (mut lost, mut not_linearizable) = (0, 0);
    for seed in 0..1000 {
        let report = run_naive(&Config::new(seed));
        let has = |prefix| {
            report
                .violations
                .iter()
                .any(|v| v.description.starts_with(prefix))
        };
        if has(NOT_LINEARIZABLE) {
            not_linearizable += 1;
        }
        if has(LOST_WRITE) {
            lost += 1;
            assert!(
                has(NOT_LINEARIZABLE),
                "seed {seed}: a lost write, yet linearizable"
            );
        }
    }
    println!("naive, seeds 0-999: {lost} with a lost write, {not_linearizable} not linearizable");
    assert!(lost > 0);
}

#[derive(Debug, Clone)]
enum Never {}

impl drest_core::Message for Never {
    fn name(&self) -> &'static str {
        match *self {}
    }
}

/// A store that applies each request at once to one map shared by the
/// cluster and answers later, but applies a retried operation again: a
/// delete retried after it took effect answers "did not exist", and a put
/// retried late can overwrite a newer value. The lost-write check rarely
/// sees it; linearizability does.
struct AtLeastOnce {
    map: Rc<RefCell<BTreeMap<Vec<u8>, Vec<u8>>>>,
    pending: BTreeMap<TimerId, (RequestId, Response)>,
    next_timer: TimerId,
}

impl Node for AtLeastOnce {
    type Message = Never;

    fn on_start<C: Context<Never>>(&mut self, _ctx: &mut C) {}

    fn on_message<C: Context<Never>>(&mut self, _ctx: &mut C, _from: NodeId, _message: Never) {}

    fn on_timer<C: Context<Never>>(&mut self, ctx: &mut C, timer: TimerId) {
        let (request, response) = self.pending.remove(&timer).unwrap();
        ctx.respond(request, Ok(response));
    }

    fn on_request<C: Context<Never>>(
        &mut self,
        ctx: &mut C,
        request: RequestId,
        _session: Session,
        command: Command,
    ) {
        let mut map = self.map.borrow_mut();
        let response = match command {
            Command::Put { key, value } => {
                map.insert(key, value);
                Response::Ok
            }
            Command::Get { key } => Response::Value(map.get(&key).cloned()),
            Command::Delete { key } => Response::Deleted(map.remove(&key).is_some()),
        };
        self.next_timer += 1;
        self.pending.insert(self.next_timer, (request, response));
        let delay = ctx.random() % 300;
        ctx.set_timer(delay, self.next_timer);
    }
}

#[test]
fn the_checker_finds_operations_applied_twice_that_lose_no_write() {
    let mut only_linearizability = 0;
    for seed in 0..30 {
        let mut config = Config::new(seed).without_faults();
        config.duration = 3_000;
        config.trace = true;
        let map = Rc::new(RefCell::new(BTreeMap::new()));
        let report = run(&config, |_, _| AtLeastOnce {
            map: Rc::clone(&map),
            pending: BTreeMap::new(),
            next_timer: 0,
        });
        let has = |prefix| {
            report
                .violations
                .iter()
                .any(|v| v.description.starts_with(prefix))
        };
        if has(NOT_LINEARIZABLE) && !has(LOST_WRITE) {
            only_linearizability += 1;
            // The violation is in the trace too.
            let trace = report.trace.unwrap();
            assert!(
                trace.contains(r#""kind":"violation","description":"not linearizable: on key"#)
            );
        }
    }
    assert!(
        only_linearizability > 0,
        "the checker never went beyond the lost-write check"
    );
}

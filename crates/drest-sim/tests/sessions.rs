//! Milestone 4, part 1: client sessions, the `not leader` answer, and the
//! checks on what nodes report (oracle 2 of milestone 4, through whole
//! runs; the checks also have unit tests in `src/checks.rs`).

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use drest_core::{
    Applied, Command, Context, Error, Message, Node, NodeId, RequestId, Response, Role, Session,
    TimerId,
};
use drest_sim::{Config, Protocol, run, run_naive, run_raft, simulate};

#[derive(Debug, Clone)]
enum Never {}

impl Message for Never {
    fn name(&self) -> &'static str {
        match *self {}
    }
}

fn json(line: &str) -> serde_json::Value {
    serde_json::from_str(line).unwrap()
}

fn events<'a>(trace: &'a str, kind: &'a str) -> impl Iterator<Item = serde_json::Value> + 'a {
    trace
        .lines()
        .skip(1)
        .map(json)
        .filter(move |e| e["kind"] == kind)
}

/// A store where only `leader` applies operations, to a map shared by the
/// cluster; the other nodes answer `not leader` with `hint`.
struct Fixed {
    leader: NodeId,
    hint: Option<NodeId>,
    data: Rc<RefCell<BTreeMap<Vec<u8>, Vec<u8>>>>,
}

fn fixed(leader: NodeId, hint: Option<NodeId>) -> impl FnMut(NodeId, drest_sim::SimDisk) -> Fixed {
    let data = Rc::new(RefCell::new(BTreeMap::new()));
    move |_, _| Fixed {
        leader,
        hint,
        data: Rc::clone(&data),
    }
}

impl Node for Fixed {
    type Message = Never;

    fn on_start<C: Context<Never>>(&mut self, _ctx: &mut C) {}

    fn on_message<C: Context<Never>>(&mut self, _ctx: &mut C, _from: NodeId, _message: Never) {}

    fn on_timer<C: Context<Never>>(&mut self, _ctx: &mut C, _timer: TimerId) {}

    fn on_request<C: Context<Never>>(
        &mut self,
        ctx: &mut C,
        request: RequestId,
        _session: Session,
        command: Command,
    ) {
        if ctx.id() != self.leader {
            ctx.respond(request, Err(Error::NotLeader { leader: self.hint }));
            return;
        }
        let mut data = self.data.borrow_mut();
        let response = match command {
            Command::Put { key, value } => {
                data.insert(key, value);
                Response::Ok
            }
            Command::Get { key } => Response::Value(data.get(&key).cloned()),
            Command::Delete { key } => Response::Deleted(data.remove(&key).is_some()),
        };
        ctx.respond(request, Ok(response));
    }
}

#[test]
fn clients_follow_the_leader_hint() {
    for seed in 0..20 {
        let mut config = Config::new(seed).without_faults();
        config.duration = 2_000;
        config.trace = true;
        let report = run(&config, fixed(3, Some(3)));
        assert_eq!(report.violations, [], "seed {seed}");
        let trace = report.trace.unwrap();

        // Every operation sent first to node 1 is redirected to node 3,
        // and only node 3 ever gives a real answer.
        let hints: Vec<_> = events(&trace, "client_response")
            .filter(|e| e["ok"] == false)
            .collect();
        assert!(!hints.is_empty(), "seed {seed}");
        assert!(hints.iter().all(|e| e["leader"] == 3 && e["node"] == 1));
        assert!(
            events(&trace, "client_response")
                .filter(|e| e["ok"] == true)
                .all(|e| e["node"] == 3)
        );
        // No request goes to node 2: the hint skips it.
        assert_eq!(
            events(&trace, "client_request")
                .filter(|e| e["node"] == 2)
                .count(),
            0,
            "seed {seed}"
        );
        let operations = report.history.operations();
        let answered = operations.iter().filter(|o| o.completed.is_some()).count();
        assert!(answered + 3 >= operations.len(), "seed {seed}");
        assert!(
            operations
                .iter()
                .filter_map(|o| o.completed.as_ref())
                .all(|c| c.node == 3 && c.result.is_ok())
        );
    }
}

#[test]
fn without_a_hint_clients_try_the_next_node_at_once() {
    let mut config = Config::new(1).without_faults();
    config.duration = 2_000;
    config.trace = true;
    let report = run(&config, fixed(3, None));
    assert_eq!(report.violations, []);
    for operation in report.history.operations() {
        let Some(done) = &operation.completed else {
            continue;
        };
        assert_eq!(done.node, 3);
        // Three trips at most 10 ms each way: far less than the 100 ms
        // timeout the client would otherwise wait for.
        assert!(done.at.time - operation.invoked.time <= 60);
    }
    let trace = report.trace.unwrap();
    assert!(events(&trace, "client_request").any(|e| e["node"] == 2));
    assert!(
        events(&trace, "client_response")
            .filter(|e| e["ok"] == false)
            .all(|e| e.get("leader").is_none())
    );
}

#[test]
fn retries_keep_the_operation_number() {
    for seed in 0..50 {
        let mut config = Config::new(seed);
        config.trace = true;
        let trace = run_naive(&config).trace.unwrap();
        // For each client: the operation number grows by one for each new
        // operation, and a retry repeats the operation exactly.
        let mut last: BTreeMap<u64, (u64, String)> = BTreeMap::new();
        let mut retries = 0;
        for event in events(&trace, "client_request") {
            let client = event["client"].as_u64().unwrap();
            let seq = event["seq"].as_u64().unwrap();
            let what = format!("{} {} {}", event["op"], event["key"], event["value"]);
            match last.get(&client) {
                None => assert_eq!(seq, 1, "seed {seed}"),
                Some((previous, previous_what)) if *previous == seq => {
                    assert_eq!(&what, previous_what, "seed {seed}");
                    retries += 1;
                }
                Some((previous, _)) => assert_eq!(seq, previous + 1, "seed {seed}"),
            }
            last.insert(client, (seq, what));
        }
        assert!((1..=3).contains(&last.len()), "seed {seed}");
        if seed == 0 {
            assert!(retries > 0, "seed 0 has no retry");
        }
    }
}

/// A node that misbehaves in the way `fault` says, to show that the
/// simulator catches it.
#[derive(Clone, Copy)]
enum Fault {
    /// Every node claims to lead term 1.
    EveryoneLeads,
    /// Each node applies an entry of its own at index 1.
    Diverge,
    /// Node 1 applies every operation twice.
    Twice,
}

struct Liar {
    fault: Fault,
    index: u64,
}

impl Node for Liar {
    type Message = Never;

    fn on_start<C: Context<Never>>(&mut self, ctx: &mut C) {
        match self.fault {
            Fault::EveryoneLeads => ctx.role_changed(Role::Leader, 1),
            Fault::Diverge => ctx.applied(Applied {
                index: 1,
                term: ctx.id(),
                operation: None,
                effective: true,
            }),
            Fault::Twice => {}
        }
    }

    fn on_message<C: Context<Never>>(&mut self, _ctx: &mut C, _from: NodeId, _message: Never) {}

    fn on_timer<C: Context<Never>>(&mut self, _ctx: &mut C, _timer: TimerId) {}

    fn on_request<C: Context<Never>>(
        &mut self,
        ctx: &mut C,
        request: RequestId,
        session: Session,
        command: Command,
    ) {
        if let Fault::Twice = self.fault {
            // Only node 1 keeps a log, so indices never clash between nodes.
            if ctx.id() == 1 {
                for _ in 0..2 {
                    self.index += 1;
                    ctx.applied(Applied {
                        index: self.index,
                        term: 1,
                        operation: Some((session, command.clone())),
                        effective: true,
                    });
                }
            }
        }
        ctx.respond(request, Err(Error::EmptyKey));
    }
}

fn liars(fault: Fault) -> impl FnMut(NodeId, drest_sim::SimDisk) -> Liar {
    move |_, _| Liar { fault, index: 0 }
}

fn first_violation(fault: Fault) -> String {
    let mut config = Config::new(0).without_faults();
    config.duration = 500;
    config.trace = true;
    let report = run(&config, liars(fault));
    let trace = report.trace.unwrap();
    let first = report.violations.first().expect("a violation").clone();
    assert!(
        events(&trace, "violation").any(|e| e["description"] == first.description.as_str()),
        "the violation is in the trace"
    );
    first.description
}

#[test]
fn the_simulator_catches_two_leaders_in_a_term() {
    assert_eq!(
        first_violation(Fault::EveryoneLeads),
        "two leaders in term 1: node 1 and then node 2"
    );
}

#[test]
fn the_simulator_catches_nodes_that_apply_different_entries() {
    assert_eq!(
        first_violation(Fault::Diverge),
        "different entries at index 1: node 1 applied an empty entry of term 1 \
         and node 2 applied an empty entry of term 2"
    );
}

#[test]
fn the_simulator_catches_an_operation_applied_twice() {
    assert!(first_violation(Fault::Twice).starts_with("operation applied twice: node 1"));
}

#[test]
fn roles_and_applied_entries_appear_in_the_trace() {
    let mut config = Config::new(0).without_faults();
    config.duration = 200;
    config.trace = true;
    let trace = run(&config, liars(Fault::EveryoneLeads)).trace.unwrap();
    let roles: Vec<_> = events(&trace, "role_changed").collect();
    assert_eq!(roles.len(), 3);
    assert!(
        roles
            .iter()
            .all(|e| e["role"] == "leader" && e["term"] == 1)
    );

    let trace = run(&config, liars(Fault::Diverge)).trace.unwrap();
    let applied: Vec<_> = events(&trace, "entry_applied").collect();
    assert_eq!(applied.len(), 3);
    assert!(
        applied
            .iter()
            .all(|e| e["index"] == 1 && e["term"] == e["node"])
    );
}

#[test]
fn naive_replication_reports_no_roles_or_entries() {
    let mut config = Config::new(3);
    config.trace = true;
    let trace = run_naive(&config).trace.unwrap();
    assert_eq!(events(&trace, "role_changed").count(), 0);
    assert_eq!(events(&trace, "entry_applied").count(), 0);
}

#[test]
fn the_protocol_is_chosen_by_name() {
    assert_eq!(Protocol::from_name("raft"), Some(Protocol::Raft));
    assert_eq!(Protocol::from_name("naive"), Some(Protocol::Naive));
    assert_eq!(Protocol::from_name("paxos"), None);
    let mut config = Config::new(9);
    config.trace = true;
    // Raft is the default.
    assert_eq!(config.protocol, Protocol::Raft);
    let report = simulate(&config);
    assert_eq!(report.trace, run_raft(&config).trace);
    let header = json(report.trace.as_deref().unwrap().lines().next().unwrap());
    assert_eq!(header["protocol"], "raft");
    assert_eq!(header["version"], 3);
    config.protocol = Protocol::Naive;
    let report = simulate(&config);
    assert_eq!(report.trace, run_naive(&config).trace);
    let header = json(report.trace.as_deref().unwrap().lines().next().unwrap());
    assert_eq!(header["protocol"], "naive");
}

/// A node that, every time it starts, rebuilds its state by applying the
/// same first log entry again, as a Raft node without snapshots does.
struct Replayer;

impl Node for Replayer {
    type Message = Never;

    fn on_start<C: Context<Never>>(&mut self, ctx: &mut C) {
        let put = Command::Put {
            key: b"x".to_vec(),
            value: b"1".to_vec(),
        };
        ctx.applied(Applied {
            index: 1,
            term: 1,
            operation: Some((Session { client: 1, seq: 1 }, put)),
            effective: true,
        });
    }

    fn on_message<C: Context<Never>>(&mut self, _ctx: &mut C, _from: NodeId, _message: Never) {}

    fn on_timer<C: Context<Never>>(&mut self, _ctx: &mut C, _timer: TimerId) {}

    fn on_request<C: Context<Never>>(
        &mut self,
        ctx: &mut C,
        request: RequestId,
        _session: Session,
        _command: Command,
    ) {
        ctx.respond(request, Err(Error::EmptyKey));
    }
}

#[test]
fn a_node_that_restarts_may_apply_its_log_again() {
    let mut restarts = 0;
    for seed in 0..20 {
        let report = run(&Config::new(seed), |_, _| Replayer);
        assert_eq!(report.violations, [], "seed {seed}");
        restarts += report.stats.restarts;
    }
    assert!(restarts > 0, "no node restarted");
}

#[test]
fn only_naive_replication_needs_a_timeout_longer_than_a_round_trip() {
    let mut config = Config::new(0);
    config.client_timeout = 20;
    assert_eq!(config.validate(), Ok(()));
    config.protocol = Protocol::Naive;
    assert!(config.validate().is_err());
}

#[test]
fn times_past_the_limit_are_refused_for_every_protocol() {
    for protocol in Protocol::ALL {
        let mut config = Config::new(0);
        config.protocol = protocol;
        config.duration = drest_sim::MAX_TIME;
        assert_eq!(config.validate(), Ok(()), "{}", protocol.name());
        config.duration = drest_sim::MAX_TIME + 1;
        assert!(config.validate().is_err(), "{}", protocol.name());
    }
}

//! The simulator's behaviour as a whole: the run follows its settings, and
//! the checker sees lost writes made by a broken node.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use drest_core::{
    Command, Context, Error, Message, Node, NodeId, RequestId, Response, Session, TimerId,
};
use drest_sim::{Config, run, run_naive};

#[test]
fn without_faults_the_naive_protocol_loses_nothing() {
    // Clients only move away from node 1 when it stops answering, which
    // takes a crash or a partition: none happen without faults.
    for seed in 0..50 {
        let report = run_naive(&Config::new(seed).without_faults());
        assert_eq!(report.violations, [], "seed {seed}");
        assert_eq!(report.stats.messages_dropped, 0, "seed {seed}");
        assert!(report.stats.operations_completed > 500, "seed {seed}");
    }
}

#[test]
fn the_network_loses_about_one_message_in_a_hundred() {
    let (mut sent, mut dropped) = (0, 0);
    for seed in 0..20 {
        let mut config = Config::new(seed);
        config.faults = false; // Crashes and partitions lose messages too.
        let stats = run_naive(&config).stats;
        sent += stats.messages_sent;
        dropped += stats.messages_dropped;
    }
    let per_thousand = dropped * 1000 / sent;
    assert!((7..=13).contains(&per_thousand), "{dropped} of {sent} lost");
}

#[test]
fn the_trace_follows_the_settings() {
    let mut config = Config::new(5);
    config.nodes = 4;
    config.duration = 300;
    config.trace = true;
    let trace = run_naive(&config).trace.unwrap();
    let mut lines = trace.lines();
    assert_eq!(
        lines.next(),
        Some(
            r#"{"format":"drest-trace","version":3,"nodes":[1,2,3,4],"seed":5,"protocol":"naive"}"#
        )
    );
    let mut last = 0;
    for line in lines {
        let event: serde_json::Value = serde_json::from_str(line).unwrap();
        let t = event["t"].as_u64().unwrap();
        assert!(t >= last && t <= 300, "time {t} after {last}");
        last = t;
    }
}

#[test]
#[should_panic(expected = "the seed must be at most")]
fn seeds_beyond_what_javascript_reads_exactly_are_refused() {
    run_naive(&Config::new(1 << 53));
}

/// A store that forgets every third `put` but still confirms it.
struct Forgetful {
    data: std::collections::BTreeMap<Vec<u8>, Vec<u8>>,
    puts: u64,
}

#[derive(Debug, Clone)]
struct Never;

impl Message for Never {
    fn name(&self) -> &'static str {
        "Never"
    }
}

impl Node for Forgetful {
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
        let response: Result<Response, Error> = Ok(match command {
            Command::Put { key, value } => {
                self.puts += 1;
                if !self.puts.is_multiple_of(3) {
                    self.data.insert(key, value);
                }
                Response::Ok
            }
            Command::Get { key } => Response::Value(self.data.get(&key).cloned()),
            Command::Delete { key } => Response::Deleted(self.data.remove(&key).is_some()),
        });
        ctx.respond(request, response);
    }
}

#[test]
fn the_checker_catches_a_store_that_forgets_writes() {
    let mut config = Config::new(9).without_faults();
    config.nodes = 1;
    config.trace = true;
    let report = run(&config, |_, _| Forgetful {
        data: Default::default(),
        puts: 0,
    });
    assert!(!report.violations.is_empty());
    let trace = report.trace.unwrap();
    assert!(trace.contains(r#""kind":"violation","description":"lost write: get"#));
}

/// A correct store that answers slowly: every node applies each request at
/// once to one map shared by the whole cluster, then answers 0 to 299 ms
/// later, often after the client has given up and moved to the next node.
/// A retry of an operation already applied gets the first answer again,
/// so each operation takes effect once.
struct Slow {
    data: Rc<RefCell<Shared>>,
    pending: BTreeMap<TimerId, (RequestId, Response)>,
    next_timer: TimerId,
}

/// The map, and the answer to each operation already applied.
#[derive(Default)]
struct Shared {
    map: BTreeMap<Vec<u8>, Vec<u8>>,
    answers: BTreeMap<Session, Response>,
}

impl Slow {
    fn cluster() -> impl FnMut(NodeId, drest_sim::SimDisk) -> Slow {
        let data = Rc::new(RefCell::new(Shared::default()));
        move |_, _| Slow {
            data: Rc::clone(&data),
            pending: BTreeMap::new(),
            next_timer: 0,
        }
    }
}

impl Node for Slow {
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
        session: Session,
        command: Command,
    ) {
        let mut shared = self.data.borrow_mut();
        let Shared { map, answers } = &mut *shared;
        let response = answers
            .entry(session)
            .or_insert_with(|| match command {
                Command::Put { key, value } => {
                    map.insert(key, value);
                    Response::Ok
                }
                Command::Get { key } => Response::Value(map.get(&key).cloned()),
                Command::Delete { key } => Response::Deleted(map.remove(&key).is_some()),
            })
            .clone();
        self.next_timer += 1;
        self.pending.insert(self.next_timer, (request, response));
        let delay = ctx.random() % 300;
        ctx.set_timer(delay, self.next_timer);
    }
}

#[test]
fn clients_move_to_the_next_node_and_ignore_late_answers() {
    for seed in 0..30 {
        let mut config = Config::new(seed).without_faults();
        config.duration = 3_000;
        config.trace = true;
        let report = run(&config, Slow::cluster());
        assert_eq!(report.violations, [], "seed {seed}");

        let trace = report.trace.unwrap();
        let requests_to = |node: u64| {
            trace
                .lines()
                .filter(|l| l.contains(r#""kind":"client_request""#))
                .filter(|l| l.contains(&format!(r#""node":{node},"#)))
                .count()
        };
        assert!(
            requests_to(2) > 0 && requests_to(3) > 0,
            "seed {seed}: no failover"
        );

        // Every answer is in the trace, late ones included, but each
        // operation completes once, with the answer to its latest request.
        let answers = trace.matches(r#""kind":"client_response""#).count() as u64;
        assert!(answers > report.stats.operations_completed, "seed {seed}");
        let completed = report
            .history
            .operations()
            .iter()
            .filter(|op| op.completed.is_some())
            .count() as u64;
        assert_eq!(completed, report.stats.operations_completed, "seed {seed}");
        assert!(report.stats.requests > completed, "seed {seed}: no retry");
    }
}

#[test]
#[should_panic(expected = "the client timeout must be longer than two message delays")]
fn a_timeout_shorter_than_a_round_trip_is_refused() {
    let mut config = Config::new(0);
    config.client_timeout = 20;
    run_naive(&config);
}

/// A broken node that answers every request twice.
struct Twice;

impl Node for Twice {
    type Message = Never;

    fn on_start<C: Context<Never>>(&mut self, _ctx: &mut C) {}

    fn on_message<C: Context<Never>>(&mut self, _ctx: &mut C, _from: NodeId, _message: Never) {}

    fn on_timer<C: Context<Never>>(&mut self, _ctx: &mut C, _timer: TimerId) {}

    fn on_request<C: Context<Never>>(
        &mut self,
        ctx: &mut C,
        request: RequestId,
        _session: Session,
        _command: Command,
    ) {
        ctx.respond(request, Ok(Response::Ok));
        ctx.respond(request, Ok(Response::Ok));
    }
}

#[test]
#[should_panic(expected = "which is not waiting for an answer")]
fn a_node_that_answers_twice_is_a_bug() {
    run(&Config::new(0), |_, _| Twice);
}

#[derive(Debug, Clone)]
struct AnswerFor(RequestId);

impl Message for AnswerFor {
    fn name(&self) -> &'static str {
        "AnswerFor"
    }
}

/// A broken node that passes each request to the next node, which answers
/// it although the client never sent it there.
struct Relay;

impl Node for Relay {
    type Message = AnswerFor;

    fn on_start<C: Context<AnswerFor>>(&mut self, _ctx: &mut C) {}

    fn on_message<C: Context<AnswerFor>>(
        &mut self,
        ctx: &mut C,
        _from: NodeId,
        message: AnswerFor,
    ) {
        ctx.respond(message.0, Ok(Response::Ok));
    }

    fn on_timer<C: Context<AnswerFor>>(&mut self, _ctx: &mut C, _timer: TimerId) {}

    fn on_request<C: Context<AnswerFor>>(
        &mut self,
        ctx: &mut C,
        request: RequestId,
        _session: Session,
        _command: Command,
    ) {
        let next = ctx.id() % ctx.nodes().len() as u64 + 1;
        ctx.send(next, AnswerFor(request));
    }
}

#[test]
#[should_panic(expected = "which was sent to node 1")]
fn a_node_that_answers_a_request_sent_elsewhere_is_a_bug() {
    run(&Config::new(0).without_faults(), |_, _| Relay);
}

#[test]
fn absurd_delays_are_refused_without_overflowing() {
    let mut config = Config::new(0);
    config.max_delay = u64::MAX;
    assert!(config.validate().is_err());
}

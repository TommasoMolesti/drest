//! The simulator's behaviour as a whole: the run follows its settings, and
//! the checker sees lost writes made by a broken node.

use drest_core::{Command, Context, Error, Message, Node, NodeId, RequestId, Response, TimerId};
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
        let stats = run_naive(&Config::new(seed)).stats;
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
        Some(r#"{"format":"drest-trace","version":1,"nodes":[1,2,3,4],"seed":5}"#)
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

    fn on_request<C: Context<Never>>(&mut self, ctx: &mut C, request: RequestId, command: Command) {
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

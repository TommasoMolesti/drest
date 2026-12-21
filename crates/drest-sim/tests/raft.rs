//! Oracles 1, 3, 4, 5 and the native part of 6 of milestone 4: Raft in
//! the simulator loses nothing, applies retries once, makes progress, is
//! tested by faults that hit the leader, and is deterministic.
//!
//! These tests are owned by the maintainer (ADR 2); do not weaken them.

use std::path::PathBuf;

use drest_sim::{Config, Report, Stats, run_raft};

const SEEDS: std::ops::Range<u64> = 0..1000;

/// What a pass over many seeds found.
#[derive(Default)]
struct Totals {
    violations: Vec<(u64, String)>,
    stats: Stats,
    operations: u64,
    runs_with_answers_after_timeout: u64,
    runs_with_duplicates_skipped: u64,
}

fn run_seeds(configure: impl Fn(u64) -> Config) -> Totals {
    let mut totals = Totals::default();
    for seed in SEEDS {
        let report = run_raft(&configure(seed));
        if let Some(first) = report.violations.first() {
            totals.violations.push((seed, first.description.clone()));
        }
        let s = &report.stats;
        let t = &mut totals.stats;
        t.operations_completed += s.operations_completed;
        t.leader_crashes += s.leader_crashes;
        t.leaders_cut_off += s.leaders_cut_off;
        t.answered_after_timeout += s.answered_after_timeout;
        totals.operations += report.history.operations().len() as u64;
        if s.answered_after_timeout > 0 {
            totals.runs_with_answers_after_timeout += 1;
        }
        if s.duplicates_skipped > 0 {
            totals.runs_with_duplicates_skipped += 1;
        }
    }
    totals
}

fn answered_share(totals: &Totals) -> f64 {
    totals.stats.operations_completed as f64 / totals.operations as f64
}

/// Oracles 1, 4 (with faults) and 5 on 3 nodes, in one pass.
#[test]
fn three_nodes_lose_nothing_and_keep_answering_while_the_leader_is_hit() {
    let totals = run_seeds(Config::new);
    // Oracle 1.
    assert_eq!(totals.violations, [], "Raft on 3 nodes");
    // Oracle 4, with faults: at least half of all operations answered.
    let share = answered_share(&totals);
    println!("3 nodes: {:.1}% of operations answered", share * 100.0);
    assert!(share >= 0.5, "only {:.1}% answered", share * 100.0);
    // Oracle 5.
    println!(
        "3 nodes: leader crashed {} times, cut off {} times",
        totals.stats.leader_crashes, totals.stats.leaders_cut_off
    );
    assert!(totals.stats.leader_crashes >= 100);
    assert!(totals.stats.leaders_cut_off >= 100);
}

/// Oracles 1 and 4 (with faults) on 5 nodes.
#[test]
fn five_nodes_lose_nothing_and_keep_answering() {
    let totals = run_seeds(|seed| {
        let mut config = Config::new(seed);
        config.nodes = 5;
        config
    });
    assert_eq!(totals.violations, [], "Raft on 5 nodes");
    let share = answered_share(&totals);
    println!("5 nodes: {:.1}% of operations answered", share * 100.0);
    assert!(share >= 0.5, "only {:.1}% answered", share * 100.0);
}

/// Oracle 3: with a client timeout shorter than a commit, clients retry
/// operations that do commit, and none is applied twice or lost.
#[test]
fn retries_shorter_than_a_commit_are_safe() {
    let totals = run_seeds(|seed| {
        let mut config = Config::new(seed);
        config.client_timeout = 20;
        config
    });
    assert_eq!(totals.violations, [], "Raft with a 20 ms client timeout");
    println!(
        "20 ms timeout: {} runs answered an operation after a timeout",
        totals.runs_with_answers_after_timeout
    );
    assert!(totals.runs_with_answers_after_timeout >= 100);
    // The retries reached the log, and sessions kept them from applying
    // twice.
    println!(
        "20 ms timeout: {} runs applied a retried copy that sessions skipped",
        totals.runs_with_duplicates_skipped
    );
    assert!(totals.runs_with_duplicates_skipped >= 100);
}

/// Oracle 4, without faults: every operation sent at least a second before
/// the end is answered, and the first leader is elected within a second.
#[test]
fn without_faults_every_operation_is_answered() {
    for nodes in [3, 5] {
        for seed in 0..200 {
            let mut config = Config::new(seed).without_faults();
            config.nodes = nodes;
            config.trace = true;
            let report = run_raft(&config);
            assert_eq!(report.violations, [], "{nodes} nodes, seed {seed}");
            let cutoff = config.duration - 1_000;
            for operation in report.history.operations() {
                if operation.invoked.time <= cutoff {
                    assert!(
                        operation
                            .completed
                            .as_ref()
                            .is_some_and(|c| c.result.is_ok()),
                        "{nodes} nodes, seed {seed}: operation sent at {} ms not answered",
                        operation.invoked.time
                    );
                }
            }
            let first_leader = first_leader_time(&report).expect("a leader was elected");
            assert!(
                first_leader <= 1_000,
                "{nodes} nodes, seed {seed}: first leader at {first_leader} ms"
            );
        }
    }
}

fn first_leader_time(report: &Report) -> Option<u64> {
    report.trace.as_ref()?.lines().skip(1).find_map(|line| {
        let event: serde_json::Value = serde_json::from_str(line).unwrap();
        (event["kind"] == "role_changed" && event["role"] == "leader")
            .then(|| event["t"].as_u64().unwrap())
    })
}

/// Oracle 6, native part: Raft runs are deterministic, and the reference
/// trace for seed 42 never changes by accident. A change that alters it on
/// purpose regenerates it with
/// `DREST_BLESS=1 cargo test -p drest-sim --test raft` and says why in its
/// pull request.
#[test]
fn raft_runs_are_deterministic_and_seed_42_reproduces_the_reference() {
    for seed in 0..200 {
        let mut config = Config::new(seed);
        config.trace = true;
        let (first, second) = (run_raft(&config), run_raft(&config));
        assert_eq!(first.trace, second.trace, "seed {seed}");
        assert_eq!(first.stats, second.stats, "seed {seed}");
    }

    let mut config = Config::new(42);
    config.duration = 1_000;
    config.trace = true;
    let trace = run_raft(&config).trace.expect("a trace");
    assert!(trace.starts_with(
        r#"{"format":"drest-trace","version":3,"nodes":[1,2,3],"seed":42,"protocol":"raft"}"#
    ));
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/reference/raft-seed-42.jsonl");
    if std::env::var_os("DREST_BLESS").is_some() {
        std::fs::write(&path, &trace).expect("write the reference trace");
        return;
    }
    let reference = std::fs::read_to_string(&path).expect("read the reference trace");
    if trace != reference {
        let line = trace
            .lines()
            .zip(reference.lines())
            .position(|(a, b)| a != b)
            .map_or_else(|| "the lengths".to_string(), |i| format!("line {}", i + 1));
        panic!(
            "the Raft trace for seed 42 differs from {} at {line}",
            path.display()
        );
    }
}

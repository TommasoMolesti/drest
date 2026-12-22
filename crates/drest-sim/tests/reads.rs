//! Oracles 3 and 6 of milestone 5a: reads skip the log, and the checker
//! catches the stale reads of a leader that answers without ReadIndex.
//!
//! These tests are owned by the maintainer (ADR 2); do not weaken them.

use drest_core::{Command, Response};
use drest_raft::RaftNode;
use drest_sim::{Config, run, run_raft};

#[test]
fn reads_skip_the_log() {
    let mut reads_answered = 0;
    for seed in 0..1000 {
        let report = run_raft(&Config::new(seed).without_faults());
        assert_eq!(report.violations, [], "seed {seed}");
        assert_eq!(
            report.stats.gets_applied, 0,
            "seed {seed}: a log entry carried a get"
        );
        reads_answered += report
            .history
            .operations()
            .iter()
            .filter(|op| matches!(op.command, Command::Get { .. }))
            .filter(|op| {
                op.completed
                    .as_ref()
                    .is_some_and(|c| matches!(c.result, Ok(Response::Value(_))))
            })
            .count();
    }
    println!("faults off, seeds 0-999: {reads_answered} reads answered, none in the log");
    assert!(
        reads_answered > 1000,
        "only {reads_answered} reads answered"
    );
}

#[test]
fn reads_without_read_index_are_caught_as_stale() {
    let mut stale = Vec::new();
    for seed in 0..1000 {
        let report = run(&Config::new(seed), |_, disk| {
            RaftNode::bootstrap(disk, 1..=3)
                .unwrap()
                .with_unsafe_reads()
        });
        if let Some(violation) = report
            .violations
            .iter()
            .find(|v| v.description.starts_with("not linearizable"))
        {
            stale.push((seed, violation.description.clone()));
        }
    }
    println!(
        "reads without ReadIndex: {} of 1000 seeds not linearizable",
        stale.len()
    );
    if let Some((seed, description)) = stale.first() {
        println!("first: seed {seed}: {description}");
    }
    assert!(!stale.is_empty(), "no seed caught a stale read");
}

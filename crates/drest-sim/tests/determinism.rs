//! Oracle 1 of milestone 3, native part: the same seed gives the same run,
//! byte for byte, and the reference trace for seed 42 never changes by
//! accident.

use std::path::PathBuf;

use drest_sim::{Config, run_naive};

/// Settings of the reference run: the defaults, for one simulated second so
/// that the file stays small.
fn reference_config() -> Config {
    let mut config = Config::new(42);
    config.duration = 1_000;
    config.trace = true;
    config
}

fn reference_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/reference/seed-42.jsonl")
}

#[test]
fn every_seed_gives_the_same_trace_twice() {
    for seed in 0..200 {
        let mut config = Config::new(seed);
        config.trace = true;
        let first = run_naive(&config);
        let second = run_naive(&config);
        assert_eq!(
            first.trace, second.trace,
            "seed {seed} gave two different traces"
        );
        assert_eq!(first.stats, second.stats, "seed {seed}");
        assert_eq!(first.violations, second.violations, "seed {seed}");
    }
}

#[test]
fn different_seeds_give_different_runs() {
    let mut a = Config::new(1);
    a.trace = true;
    let mut b = Config::new(2);
    b.trace = true;
    assert_ne!(run_naive(&a).trace, run_naive(&b).trace);
}

/// The trace for seed 42 must match the committed reference exactly. A
/// change that alters it on purpose regenerates it with
/// `DREST_BLESS=1 cargo test -p drest-sim --test determinism` and says why
/// in its pull request.
#[test]
fn seed_42_reproduces_the_reference_trace() {
    let trace = run_naive(&reference_config())
        .trace
        .expect("the reference run records a trace");
    let path = reference_path();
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
            "the trace for seed 42 differs from {} at {line}",
            path.display()
        );
    }
}

//! Deterministic simulator for Drest.
//!
//! [`run`] runs a whole cluster inside one thread: nodes, network, clock,
//! disks and clients are all simulated, and the seed in [`Config`] decides
//! every random choice, so the same seed always gives the same run, trace
//! included. Nodes are protocol code written against
//! [`drest_core::Node`]. As the run goes, the [`History`] of client
//! operations is checked for lost writes, and what nodes report about their
//! roles and the log entries they apply is checked for two leaders in one
//! term, different entries at one index and operations applied twice. At
//! the end of the run, the whole history is checked for linearizability
//! ([`linearizability`]).
//!
//! [`simulate`] runs Raft ([`drest_raft::RaftNode`]) by default.
//! [`naive::NaiveNode`] is a replication protocol that is wrong on purpose,
//! used to show that the simulator finds bugs. See
//! `docs/milestones/m3-deterministic-simulator.md` and
//! `docs/milestones/m4-raft-basic.md`.

mod checks;
mod disk;
mod history;
pub mod linearizability;
pub mod naive;
mod rng;
mod sim;
mod trace;

pub use disk::SimDisk;
pub use history::{Completion, History, Operation, Stamp, Violation};
pub use rng::{MAX_SEED, Rng};
pub use sim::{Config, MAX_TIME, Protocol, Report, Stats, run};
pub use trace::{Event, TRACE_VERSION, TraceWriter};

/// Runs the protocol [`Config::protocol`] names with the settings in
/// `config`.
pub fn simulate(config: &Config) -> Report {
    match config.protocol {
        Protocol::Raft => run_raft(config),
        Protocol::Naive => run_naive(config),
    }
}

/// Runs Raft with the settings in `config`, whatever protocol it names.
pub fn run_raft(config: &Config) -> Report {
    let config = Config {
        protocol: Protocol::Raft,
        ..config.clone()
    };
    run(&config, |_, disk| {
        drest_raft::RaftNode::bootstrap(disk, 1..=config.nodes)
            .expect("a simulated disk always opens")
    })
}

/// Runs the naive replication protocol with the settings in `config`,
/// whatever protocol it names.
pub fn run_naive(config: &Config) -> Report {
    let config = Config {
        protocol: Protocol::Naive,
        ..config.clone()
    };
    run(&config, |_, disk| {
        naive::NaiveNode::open(disk).expect("a simulated disk always opens")
    })
}

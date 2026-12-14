//! Deterministic simulator for Drest.
//!
//! [`run`] runs a whole cluster inside one thread: nodes, network, clock,
//! disks and clients are all simulated, and the seed in [`Config`] decides
//! every random choice, so the same seed always gives the same run, trace
//! included. Nodes are protocol code written against
//! [`drest_core::Node`]; the [`History`] of client operations is checked for
//! lost writes as the run goes.
//!
//! [`naive::NaiveNode`] is a replication protocol that is wrong on purpose,
//! used to show that the simulator finds bugs. See
//! `docs/milestones/m3-deterministic-simulator.md`.

mod disk;
mod history;
pub mod naive;
mod rng;
mod sim;
mod trace;

pub use disk::SimDisk;
pub use history::{Completion, History, Operation, Stamp, Violation};
pub use rng::{MAX_SEED, Rng};
pub use sim::{Config, Report, Stats, run};
pub use trace::{Event, TRACE_VERSION, TraceWriter};

/// Runs the naive replication protocol with the settings in `config`.
pub fn run_naive(config: &Config) -> Report {
    run(config, |_, disk| {
        naive::NaiveNode::open(disk).expect("a simulated disk always opens")
    })
}

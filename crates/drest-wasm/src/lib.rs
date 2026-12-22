//! WebAssembly bindings that let the Drest visualizer run the simulator.
//!
//! The visualizer calls [`simulate`] to get the trace of a seed and
//! [`find_bug`] to look for a seed in which the checker reports a violation.
//! Both take the protocol by name: `"raft"`, or `"naive"`, which is wrong
//! on purpose, and both can add and remove nodes during the run, with
//! Raft only. JavaScript numbers are floating point, so seeds cross the
//! boundary as `f64` and are checked to be whole numbers from 0 to
//! [`MAX_SEED`]; the simulation itself uses integers only.

use drest_sim::{Config, MAX_SEED, Protocol, simulate as run};
use wasm_bindgen::prelude::*;

/// Runs `seed` of `protocol` with the default settings, `nodes` nodes and
/// `duration` simulated milliseconds, and returns its trace as JSON Lines.
/// With `membership`, nodes join and leave during the run.
#[wasm_bindgen]
pub fn simulate(
    seed: f64,
    nodes: u32,
    duration: u32,
    protocol: &str,
    membership: Option<bool>,
) -> Result<String, JsError> {
    trace(seed, nodes, duration, protocol, membership == Some(true))
        .map_err(|problem| JsError::new(&problem))
}

/// Tries seeds `from`, `from + 1`, … up to `count` of them, running
/// `protocol` with the default settings, and returns the first one in which
/// the checker reports a violation, or `undefined` if none does.
#[wasm_bindgen(js_name = findBug)]
pub fn find_bug(
    from: f64,
    count: u32,
    protocol: &str,
    membership: Option<bool>,
) -> Result<Option<f64>, JsError> {
    first_failing_seed(from, count, protocol, membership == Some(true))
        .map(|seed| seed.map(|s| s as f64))
        .map_err(|problem| JsError::new(&problem))
}

/// The largest seed, for the visualizer's input field.
#[wasm_bindgen(js_name = maxSeed)]
pub fn max_seed() -> f64 {
    MAX_SEED as f64
}

/// The trace of `seed`, or why the settings are refused.
pub fn trace(
    seed: f64,
    nodes: u32,
    duration: u32,
    protocol: &str,
    membership: bool,
) -> Result<String, String> {
    let mut config = settings(whole_seed(seed)?, protocol_named(protocol)?, membership);
    config.nodes = u64::from(nodes);
    config.duration = u64::from(duration);
    config.trace = true;
    config.validate()?;
    Ok(run(&config).trace.expect("the trace was asked for"))
}

/// The first seed from `from` on, among `count`, with a violation.
pub fn first_failing_seed(
    from: f64,
    count: u32,
    protocol: &str,
    membership: bool,
) -> Result<Option<u64>, String> {
    let from = whole_seed(from)?;
    let protocol = protocol_named(protocol)?;
    settings(from, protocol, membership).validate()?;
    let end = from.saturating_add(u64::from(count)).min(MAX_SEED + 1);
    Ok((from..end).find(|&seed| {
        !run(&settings(seed, protocol, membership))
            .violations
            .is_empty()
    }))
}

/// The default settings for `seed`, with or without membership changes.
fn settings(seed: u64, protocol: Protocol, membership: bool) -> Config {
    let config = Config {
        protocol,
        ..Config::new(seed)
    };
    if membership {
        config.with_membership_changes()
    } else {
        config
    }
}

fn protocol_named(name: &str) -> Result<Protocol, String> {
    Protocol::from_name(name).ok_or_else(|| {
        let names: Vec<_> = Protocol::ALL.iter().map(|p| p.name()).collect();
        format!("unknown protocol {name:?}; known: {}", names.join(", "))
    })
}

/// Converts a JavaScript number to a seed, refusing anything that is not a
/// whole number from 0 to [`MAX_SEED`].
fn whole_seed(seed: f64) -> Result<u64, String> {
    if seed.is_finite() && seed >= 0.0 && seed.fract() == 0.0 && seed <= MAX_SEED as f64 {
        Ok(seed as u64)
    } else {
        Err(format!("a seed is a whole number from 0 to {MAX_SEED}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seeds_must_be_whole_numbers_in_range() {
        assert_eq!(whole_seed(0.0), Ok(0));
        assert_eq!(whole_seed(MAX_SEED as f64), Ok(MAX_SEED));
        for bad in [-1.0, 0.5, f64::NAN, f64::INFINITY, MAX_SEED as f64 + 2.0] {
            assert!(whole_seed(bad).is_err(), "{bad} accepted");
        }
    }

    #[test]
    fn the_trace_is_the_simulators_trace() {
        for protocol in Protocol::ALL {
            let mut config = Config::new(42);
            config.protocol = protocol;
            config.duration = 1_000;
            config.trace = true;
            assert_eq!(
                trace(42.0, 3, 1_000, protocol.name(), false),
                Ok(run(&config).trace.unwrap())
            );
            assert!(trace(42.0, 0, 1_000, protocol.name(), false).is_err());
        }
        assert!(
            trace(42.0, 3, 1_000, "paxos", false)
                .unwrap_err()
                .contains("raft, naive")
        );
    }

    #[test]
    fn members_change_only_when_asked_and_only_with_raft() {
        let mut config = Config::new(17).with_membership_changes();
        config.trace = true;
        let changing = trace(17.0, 3, 10_000, "raft", true).unwrap();
        assert_eq!(Some(&changing), run(&config).trace.as_ref());
        assert_ne!(Ok(changing), trace(17.0, 3, 10_000, "raft", false));
        assert!(trace(17.0, 3, 10_000, "naive", true).is_err());
        assert_eq!(first_failing_seed(0.0, 50, "raft", true), Ok(None));
        assert!(first_failing_seed(0.0, 1, "naive", true).is_err());
    }

    #[test]
    fn find_bug_returns_the_first_failing_seed() {
        let first = (0..)
            .find(|&s| !drest_sim::run_naive(&Config::new(s)).violations.is_empty())
            .unwrap();
        assert_eq!(
            first_failing_seed(0.0, 100, "naive", false),
            Ok(Some(first))
        );
        assert_eq!(first_failing_seed(0.0, 0, "naive", false), Ok(None));
        assert_eq!(
            first_failing_seed(MAX_SEED as f64, 10, "naive", false).map(|_| ()),
            Ok(())
        );
        assert_eq!(first_failing_seed(0.0, 100, "raft", false), Ok(None));
        assert!(first_failing_seed(0.0, 1, "paxos", false).is_err());
    }
}

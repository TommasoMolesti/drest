//! Oracles 1 to 5 and the native part of 8 of milestone 5b: nodes join and
//! leave the cluster while clients use it, and nothing is lost.
//!
//! These tests are owned by the maintainer (ADR 2); do not weaken them.

use std::cell::Cell;
use std::rc::Rc;

use drest_core::{
    Command, Configuration, ConfigurationEvent, Context, MembershipChange, Message, Node, NodeId,
    RequestId, Session, TimerId,
};
use drest_raft::{RaftMessage, RaftNode};
use drest_sim::{Config, Protocol, SimDisk, raft_node, run, run_raft};

const SEEDS: std::ops::Range<u64> = 0..1000;

fn config(seed: u64) -> Config {
    Config::new(seed).with_membership_changes()
}

/// Oracles 1 and 3 with default settings, and oracle 2. The simulator
/// checks oracle 3 in every run, and reports a violation.
#[test]
fn members_change_and_nothing_is_lost() {
    let mut runs = [0; 5];
    for seed in SEEDS {
        let report = run_raft(&config(seed));
        assert_eq!(report.violations, [], "seed {seed}");
        let s = &report.stats;
        let happened = [
            s.voters_added,
            s.voters_removed,
            s.leaders_removed,
            s.grown_to_five,
            s.back_to_three,
        ];
        for (runs, times) in runs.iter_mut().zip(happened) {
            *runs += u64::from(times > 0);
        }
    }
    let [added, removed, leaders, five, three] = runs;
    println!(
        "of 1000 runs: {added} added a voter, {removed} removed one, {leaders} removed their \
         leader, {five} reached 5 voters, {three} then went back to 3"
    );
    assert!(runs.iter().all(|&runs| runs >= 100), "{runs:?}");
}

/// Oracle 1 with clients that give up before most operations commit.
#[test]
fn members_change_and_retries_are_safe() {
    for seed in SEEDS {
        let mut config = config(seed);
        config.client_timeout = 20;
        let report = run_raft(&config);
        assert_eq!(report.violations, [], "seed {seed}");
    }
}

/// What the nodes of a run did with requests for votes that came from a
/// node that is not a voter in the configuration they used.
#[derive(Default)]
struct FromOutside {
    requests: Cell<u64>,
    terms_raised: Cell<u64>,
}

/// A Raft node that watches requests for votes from outside.
struct Watched {
    node: RaftNode<SimDisk>,
    seen: Rc<FromOutside>,
}

impl Node for Watched {
    type Message = RaftMessage;

    fn on_start<C: Context<RaftMessage>>(&mut self, ctx: &mut C) {
        self.node.on_start(ctx);
    }

    fn on_message<C: Context<RaftMessage>>(
        &mut self,
        ctx: &mut C,
        from: NodeId,
        message: RaftMessage,
    ) {
        let outside =
            message.name() == "RequestVote" && !self.node.configuration().voters.contains(&from);
        let term = self.node.term();
        self.node.on_message(ctx, from, message);
        if outside {
            self.seen.requests.set(self.seen.requests.get() + 1);
            if self.node.term() > term {
                self.seen.terms_raised.set(self.seen.terms_raised.get() + 1);
            }
        }
    }

    fn on_timer<C: Context<RaftMessage>>(&mut self, ctx: &mut C, timer: TimerId) {
        self.node.on_timer(ctx, timer);
    }

    fn on_request<C: Context<RaftMessage>>(
        &mut self,
        ctx: &mut C,
        request: RequestId,
        session: Session,
        command: Command,
    ) {
        self.node.on_request(ctx, request, session, command);
    }

    fn on_membership_change<C: Context<RaftMessage>>(
        &mut self,
        ctx: &mut C,
        request: RequestId,
        change: MembershipChange,
    ) {
        self.node.on_membership_change(ctx, request, change);
    }
}

/// Oracles 4 and 5, and oracle 1 without faults.
#[test]
fn without_faults_removed_nodes_do_not_disrupt_and_clients_get_answers() {
    let seen = Rc::new(FromOutside::default());
    let (mut sent, mut answered) = (0, 0);
    let (mut changes, mut disrupted) = (0, Vec::<u64>::new());
    for seed in SEEDS {
        let config = config(seed).without_faults();
        let report = run(&config, |id, disk| Watched {
            node: raft_node(&config, id, disk).unwrap(),
            seen: Rc::clone(&seen),
        });
        assert_eq!(report.violations, [], "seed {seed}");
        sent += report.history.operations().len() as u64;
        answered += report.stats.operations_completed;
        changes += report.stats.voters_added + report.stats.voters_removed;
        if seen.terms_raised.take() > 0 {
            disrupted.push(seed);
        }
    }
    let share = answered as f64 / sent as f64;
    println!(
        "no faults: {:.2}% of {sent} operations answered, {changes} changes of voters, {} \
         requests for votes from outside",
        share * 100.0,
        seen.requests.get()
    );
    // Oracle 4, and proof that removed nodes did ask for votes.
    assert_eq!(
        disrupted, [0; 0],
        "seeds where a term was raised from outside"
    );
    assert!(seen.requests.get() >= 100);
    // Oracle 5.
    assert!(share >= 0.99, "only {:.2}% answered", share * 100.0);
}

/// Oracle 8, native part, for runs with membership changes: the same seed
/// gives the same run.
#[test]
fn runs_with_membership_changes_are_deterministic() {
    for seed in 0..100 {
        let mut config = config(seed);
        config.trace = true;
        let (first, second) = (run_raft(&config), run_raft(&config));
        assert_eq!(first.trace, second.trace, "seed {seed}");
        assert_eq!(first.stats, second.stats, "seed {seed}");
    }
}

/// Reads the trace of many runs as the visualizer does.
#[test]
fn traces_show_who_joins_and_who_leaves() {
    let mut removed_nodes = 0;
    for seed in 0..100 {
        let mut config = config(seed);
        config.trace = true;
        let trace = run_raft(&config).trace.unwrap();
        let mut lines = trace
            .lines()
            .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap());
        let header = lines.next().unwrap();
        // Three nodes, and one for each of the ten seconds.
        let ids: Vec<u64> = (1..=13).collect();
        assert_eq!(header["nodes"], serde_json::json!(ids), "seed {seed}");
        let mut started = std::collections::BTreeSet::new();
        let mut removed = std::collections::BTreeSet::new();
        for event in lines {
            let (kind, node) = (event["kind"].as_str().unwrap(), event["node"].as_u64());
            let Some(node) = node else { continue };
            // Messages may still be on their way. Clients never write to it.
            assert!(
                kind == "message_dropped" || !removed.contains(&node),
                "seed {seed}: {event} after node {node} was removed"
            );
            match kind {
                "node_started" => assert!(started.insert(node), "seed {seed}: {event}"),
                "node_removed" => assert!(removed.insert(node), "seed {seed}: {event}"),
                "configuration_changed" => {
                    let all = [&event["voters"], &event["learners"]];
                    // A node that joins learns the members from the log.
                    let from_the_start =
                        event["index"] == 0 && !all[0].as_array().unwrap().is_empty();
                    assert!(node <= 3 || !from_the_start, "seed {seed}: {event}");
                    for member in all.iter().flat_map(|ids| ids.as_array().unwrap()) {
                        // The first three all start at time 0, one by one.
                        let member = member.as_u64().unwrap();
                        assert!(member <= 3 || started.contains(&member), "{event}");
                    }
                }
                _ => assert!(started.contains(&node), "seed {seed}: {event}"),
            }
        }
        removed_nodes += removed.len();
    }
    assert!(removed_nodes >= 100, "only {removed_nodes} nodes removed");
}

#[test]
fn settings_that_cannot_change_members_are_refused() {
    let refused = |change: fn(&mut Config)| {
        let mut config = config(1);
        assert_eq!(config.validate(), Ok(()));
        change(&mut config);
        config.validate().unwrap_err()
    };
    assert!(refused(|c| c.protocol = Protocol::Naive).contains("only Raft"));
    assert!(refused(|c| c.nodes = 2).contains("3 to 5 nodes"));
    assert!(refused(|c| c.nodes = 6).contains("3 to 5 nodes"));
    assert!(refused(|c| c.duration = 1_000_001).contains("at most"));
    assert!(refused(|c| c.min_membership_interval = 0).contains("at least 1 ms"));
    assert!(refused(|c| c.min_membership_interval = 2_000).contains("larger than its maximum"));
}

#[derive(Debug, Clone)]
struct Never;

impl Message for Never {
    fn name(&self) -> &'static str {
        "Never"
    }
}

/// A node that adds two voters at once.
struct Hasty;

impl Node for Hasty {
    type Message = Never;

    fn on_start<C: Context<Never>>(&mut self, ctx: &mut C) {
        let three = Configuration::of_voters(1..=3);
        ctx.configuration(ConfigurationEvent::Started, 0, &three);
        let five = Configuration::of_voters(1..=5);
        ctx.configuration(ConfigurationEvent::Adopted, 1, &five);
    }

    fn on_message<C: Context<Never>>(&mut self, _: &mut C, _: NodeId, _: Never) {}

    fn on_timer<C: Context<Never>>(&mut self, _: &mut C, _: TimerId) {}

    fn on_request<C: Context<Never>>(&mut self, _: &mut C, _: RequestId, _: Session, _: Command) {}
}

/// The check behind oracle 3 works in a whole run.
#[test]
fn two_changes_at_once_are_reported() {
    let report = run(&config(1).without_faults(), |_, _| Hasty);
    let first = report.violations.first().expect("a violation");
    assert!(
        first.description.starts_with("more than one change"),
        "{}",
        first.description
    );
}

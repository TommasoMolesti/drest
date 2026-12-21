//! Oracles 2, 3 and 4 of milestone 3: with faults, the simulator finds the
//! bug in naive replication, raises no false alarm on a single node, and
//! every kind of fault really happens.
//!
//! These tests are owned by the maintainer (ADR 2); do not weaken them.

use drest_core::{Command, Context, Message, Node, NodeId, RequestId, Session, TimerId};
use drest_sim::{Config, Stats, run, run_naive};

const SEEDS: std::ops::Range<u64> = 0..1000;

/// Oracle 2 and 4, in one pass over the seeds: naive replication on 3
/// nodes with default settings.
#[test]
fn the_simulator_finds_lost_writes_and_every_fault_happens() {
    let mut found = Vec::new();
    let mut total = Stats::default();
    for seed in SEEDS {
        let report = run_naive(&Config::new(seed));
        if let Some(first) = report.violations.first() {
            found.push((seed, first.clone()));
        }
        let s = report.stats;
        total.process_crashes += s.process_crashes;
        total.power_losses += s.power_losses;
        total.restarts += s.restarts;
        total.partitions += s.partitions;
        total.heals += s.heals;
        total.messages_lost_by_network += s.messages_lost_by_network;
    }

    // Oracle 2: at least one seed loses a write, and replays it exactly.
    let (seed, violation) = found
        .first()
        .cloned()
        .expect("no seed from 0 to 999 found a lost write in naive replication");
    assert!(violation.description.starts_with("lost write"));
    let replay = run_naive(&Config::new(seed));
    assert_eq!(replay.violations.first(), Some(&violation), "seed {seed}");

    // Oracle 4: every fault kind happens at least 100 times.
    for (kind, count) in [
        ("process crash", total.process_crashes),
        ("power loss", total.power_losses),
        ("restart", total.restarts),
        ("partition", total.partitions),
        ("heal", total.heals),
        ("lost message", total.messages_lost_by_network),
    ] {
        assert!(count >= 100, "{kind} happened only {count} times");
    }
}

/// Oracle 3: a single node syncs every write before answering, so the
/// same faults must never make it lose one.
#[test]
fn a_single_node_never_loses_a_confirmed_write() {
    let mut crashes = 0;
    for seed in SEEDS {
        let mut config = Config::new(seed);
        config.nodes = 1;
        let report = run_naive(&config);
        assert_eq!(report.violations, [], "seed {seed}");
        crashes += report.stats.process_crashes + report.stats.power_losses;
    }
    // Turning faults off is not a way to pass this test.
    assert!(crashes >= 1000, "only {crashes} crashes");
}

#[test]
fn a_crashed_node_drops_its_messages_and_restarts_from_its_disk() {
    let mut config = Config::new(3);
    config.trace = true;
    let report = run_naive(&config);
    let config = Config::new(3);
    let trace = report.trace.unwrap();
    for kind in [
        r#""kind":"node_crashed""#,
        r#""kind":"node_restarted""#,
        r#""kind":"network_partitioned""#,
        r#""kind":"network_healed""#,
        r#""kind":"message_dropped""#,
    ] {
        assert!(trace.contains(kind), "no {kind} in the trace");
    }
    assert!(trace.contains(r#""power_loss":true"#));
    assert!(trace.contains(r#""power_loss":false"#));
    // Every crash is followed by a restart, except for nodes still down
    // when the run ends.
    let s = report.stats;
    let crashes = s.process_crashes + s.power_losses;
    assert!(s.restarts <= crashes && crashes <= s.restarts + config.nodes);
    assert_eq!(
        trace.matches(r#""kind":"node_crashed""#).count() as u64,
        crashes
    );
    assert_eq!(
        trace.matches(r#""kind":"node_restarted""#).count() as u64,
        s.restarts
    );
}

#[derive(Debug, Clone)]
struct Nothing;

impl Message for Nothing {
    fn name(&self) -> &'static str {
        "Nothing"
    }
}

/// Sets one timer when it starts, and checks that every timer it sees is
/// the one its current life set.
struct Alarm {
    started_at: u64,
    fired: bool,
}

const ALARM_DELAY: u64 = 700;

impl Node for Alarm {
    type Message = Nothing;

    fn on_start<C: Context<Nothing>>(&mut self, ctx: &mut C) {
        self.started_at = ctx.now();
        ctx.set_timer(ALARM_DELAY, 1);
    }

    fn on_message<C: Context<Nothing>>(&mut self, _ctx: &mut C, _from: NodeId, _m: Nothing) {}

    fn on_timer<C: Context<Nothing>>(&mut self, ctx: &mut C, _timer: TimerId) {
        assert!(!self.fired, "a timer fired twice in one life");
        assert_eq!(
            ctx.now(),
            self.started_at + ALARM_DELAY,
            "a timer set before a crash fired after the restart"
        );
        self.fired = true;
    }

    fn on_request<C: Context<Nothing>>(
        &mut self,
        _ctx: &mut C,
        _r: RequestId,
        _s: Session,
        _c: Command,
    ) {
    }
}

#[test]
fn timers_set_before_a_crash_never_fire_after_it() {
    let mut restarts = 0;
    for seed in 0..50 {
        let mut config = Config::new(seed);
        config.clients = 0;
        // Crashes come faster than the alarm, so many lives end before it.
        config.min_fault_interval = 50;
        config.max_fault_interval = 300;
        config.min_downtime = 10;
        config.max_downtime = 100;
        let report = run(&config, |_, _| Alarm {
            started_at: 0,
            fired: false,
        });
        restarts += report.stats.restarts;
    }
    assert!(restarts > 100, "only {restarts} restarts");
}

/// At every start, appends one byte to file `u` without syncing it and one
/// byte to file `s`, synced, after recording how long both files were.
struct Scribbler {
    disk: drest_sim::SimDisk,
    seen: std::rc::Rc<std::cell::RefCell<Vec<(usize, usize)>>>,
}

impl Node for Scribbler {
    type Message = Nothing;

    fn on_start<C: Context<Nothing>>(&mut self, _ctx: &mut C) {
        use drest_storage::Disk;
        let files = self.disk.list().unwrap();
        if files.is_empty() {
            self.disk.create("u").unwrap();
            self.disk.create("s").unwrap();
            self.disk.sync_dir().unwrap();
        }
        let len = |disk: &mut drest_sim::SimDisk, name| disk.read(name).unwrap().len();
        let lengths = (len(&mut self.disk, "u"), len(&mut self.disk, "s"));
        self.seen.borrow_mut().push(lengths);
        self.disk.append("u", b"x").unwrap();
        self.disk.append("s", b"x").unwrap();
        self.disk.sync("s").unwrap();
    }

    fn on_message<C: Context<Nothing>>(&mut self, _ctx: &mut C, _from: NodeId, _m: Nothing) {}

    fn on_timer<C: Context<Nothing>>(&mut self, _ctx: &mut C, _timer: TimerId) {}

    fn on_request<C: Context<Nothing>>(
        &mut self,
        _ctx: &mut C,
        _r: RequestId,
        _s: Session,
        _c: Command,
    ) {
    }
}

/// Runs scribblers and returns the file lengths every start saw.
fn scribble(power_loss_per_million: u64) -> Vec<(usize, usize)> {
    let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    for seed in 0..20 {
        let mut config = Config::new(seed);
        config.clients = 0;
        config.power_loss_per_million = power_loss_per_million;
        let seen = std::rc::Rc::clone(&seen);
        run(&config, move |_, disk| Scribbler {
            disk,
            seen: std::rc::Rc::clone(&seen),
        });
    }
    std::rc::Rc::try_unwrap(seen).unwrap().into_inner()
}

#[test]
fn a_power_loss_loses_unsynced_data_and_a_process_crash_does_not() {
    let all_power = scribble(1_000_000);
    assert!(
        all_power.iter().any(|&(u, s)| u < s),
        "power losses never lost unsynced bytes"
    );
    assert!(all_power.iter().all(|&(u, s)| u <= s));

    let no_power = scribble(0);
    assert!(no_power.len() > 100, "only {} starts", no_power.len());
    assert!(
        no_power.iter().all(|&(u, s)| u == s),
        "a process crash lost unsynced bytes"
    );
}

#[test]
fn no_message_crosses_a_partition_until_it_heals() {
    let mut crossings_blocked = 0;
    let mut crossings_after_heal = 0;
    for seed in 0..100 {
        let mut config = Config::new(seed);
        config.trace = true;
        let trace = run_naive(&config).trace.unwrap();
        let mut side: Option<Vec<u64>> = None;
        let mut healed: Option<Vec<u64>> = None;
        let mut senders = std::collections::BTreeMap::new();
        for line in trace.lines().skip(1) {
            let event: serde_json::Value = serde_json::from_str(line).unwrap();
            let node = event["node"].as_u64();
            match event["kind"].as_str().unwrap() {
                "network_partitioned" => {
                    let group = &event["groups"][0];
                    side = Some(
                        group
                            .as_array()
                            .unwrap()
                            .iter()
                            .map(|n| n.as_u64().unwrap())
                            .collect(),
                    );
                }
                "network_healed" => healed = side.take(),
                "message_sent" => {
                    senders.insert(event["id"].as_u64().unwrap(), node.unwrap());
                }
                kind @ ("message_delivered" | "message_dropped") => {
                    let from = senders[&event["id"].as_u64().unwrap()];
                    let to = node.unwrap();
                    if let Some(side) = &side
                        && side.contains(&from) != side.contains(&to)
                    {
                        assert_eq!(
                            kind, "message_dropped",
                            "seed {seed}: {line} crossed a partition"
                        );
                        crossings_blocked += 1;
                    }
                    if side.is_none()
                        && kind == "message_delivered"
                        && let Some(old) = &healed
                        && old.contains(&from) != old.contains(&to)
                    {
                        crossings_after_heal += 1;
                    }
                }
                _ => {}
            }
        }
    }
    assert!(
        crossings_blocked > 100,
        "only {crossings_blocked} messages stopped by partitions"
    );
    // Once healed, the former sides talk again.
    assert!(
        crossings_after_heal > 100,
        "only {crossings_after_heal} messages crossed after heals"
    );
}

/// Sends a message to the next node at every start, and checks that no
/// message sent to an earlier life of this node arrives.
struct Pinger {
    started_at: u64,
}

#[derive(Debug, Clone)]
struct Ping {
    sent_at: u64,
}

impl Message for Ping {
    fn name(&self) -> &'static str {
        "Ping"
    }
}

impl Node for Pinger {
    type Message = Ping;

    fn on_start<C: Context<Ping>>(&mut self, ctx: &mut C) {
        self.started_at = ctx.now();
        ctx.set_timer(1, 0);
    }

    fn on_message<C: Context<Ping>>(&mut self, _ctx: &mut C, _from: NodeId, ping: Ping) {
        assert!(
            ping.sent_at >= self.started_at,
            "a message sent at {} to an earlier life arrived after a restart at {}",
            ping.sent_at,
            self.started_at
        );
    }

    fn on_timer<C: Context<Ping>>(&mut self, ctx: &mut C, _timer: TimerId) {
        let me = ctx.id();
        let next = me % ctx.nodes().len() as u64 + 1;
        ctx.send(next, Ping { sent_at: ctx.now() });
        ctx.set_timer(1, 0);
    }

    fn on_request<C: Context<Ping>>(
        &mut self,
        _ctx: &mut C,
        _r: RequestId,
        _s: Session,
        _c: Command,
    ) {
    }
}

#[test]
fn messages_to_an_ended_life_are_lost_even_after_a_quick_restart() {
    for seed in 0..20 {
        let mut config = Config::new(seed);
        config.clients = 0;
        config.duration = 3_000;
        // Restarts faster than messages travel.
        config.min_delay = 5;
        config.max_delay = 50;
        config.client_timeout = 101;
        config.min_downtime = 1;
        config.max_downtime = 10;
        let report = run(&config, |_, _| Pinger { started_at: 0 });
        assert!(report.stats.restarts > 0, "seed {seed}");
    }
}

/// Answers every request at once.
struct Echo;

impl Node for Echo {
    type Message = Nothing;

    fn on_start<C: Context<Nothing>>(&mut self, _ctx: &mut C) {}

    fn on_message<C: Context<Nothing>>(&mut self, _ctx: &mut C, _from: NodeId, _m: Nothing) {}

    fn on_timer<C: Context<Nothing>>(&mut self, _ctx: &mut C, _timer: TimerId) {}

    fn on_request<C: Context<Nothing>>(
        &mut self,
        ctx: &mut C,
        request: RequestId,
        _s: Session,
        _c: Command,
    ) {
        ctx.respond(request, Ok(drest_core::Response::Ok));
    }
}

#[test]
fn client_requests_to_an_ended_life_are_lost_even_after_a_quick_restart() {
    let mut checked = 0;
    for seed in 0..20 {
        let mut config = Config::new(seed);
        config.duration = 3_000;
        config.trace = true;
        config.min_delay = 5;
        config.max_delay = 50;
        config.client_timeout = 101;
        config.min_downtime = 1;
        config.max_downtime = 10;
        let trace = run(&config, |_, _| Echo).trace.unwrap();

        // When each request was sent, and when each node last started.
        let mut sent_at = std::collections::BTreeMap::new();
        let mut started_at = std::collections::BTreeMap::new();
        for line in trace.lines().skip(1) {
            let event: serde_json::Value = serde_json::from_str(line).unwrap();
            let t = event["t"].as_u64().unwrap();
            let node = event["node"].as_u64();
            match event["kind"].as_str().unwrap() {
                "node_started" | "node_restarted" => {
                    started_at.insert(node.unwrap(), t);
                }
                "client_request" => {
                    sent_at.insert(event["id"].as_u64().unwrap(), t);
                }
                "client_response" => {
                    let sent = sent_at[&event["id"].as_u64().unwrap()];
                    let started = started_at[&node.unwrap()];
                    assert!(
                        sent >= started,
                        "seed {seed}: node {} answered a request sent at {sent} \
                         to the life that ended before its restart at {started}",
                        node.unwrap()
                    );
                    checked += 1;
                }
                _ => {}
            }
        }
    }
    assert!(checked > 1000, "only {checked} answers checked");
}

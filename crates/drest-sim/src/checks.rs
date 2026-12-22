//! Safety checks on what nodes report while a run goes: roles and applied
//! log entries. The lost-write checker, on what clients see, is in
//! [`History`](crate::History).
//!
//! - **Election safety:** at most one node becomes leader in each term.
//! - **State machine safety:** no two nodes apply different entries at the
//!   same log index.
//! - **At most once:** no node applies the same client operation twice
//!   while its state machine lives. A node that restarts rebuilds its state
//!   machine from its snapshot, or from scratch without one, and a node
//!   that installs a snapshot takes the leader's: from then on, the
//!   operations that count as applied are those the snapshot covers.
//! - **One change of members at a time:** each configuration a node starts
//!   to use has 3 to 5 voters and differs from the one it used before by a
//!   single node. A snapshot may skip several changes at once, but every
//!   snapshot a node saves must hold the configuration committed as of its
//!   last entry. Only a node that joined, and has not applied a
//!   configuration yet, may not know the members. No two nodes
//!   apply different configurations at one index, and a node that restarts
//!   still uses the configuration it used before.

use std::collections::{BTreeMap, BTreeSet};

use drest_core::{Applied, Command, Configuration, ConfigurationEvent, NodeId, Role, Session};

use crate::history::Violation;

/// How many voters a configuration may have, as the milestone says. Not
/// taken from the Raft code, which this judges.
const VOTERS: std::ops::RangeInclusive<usize> = 3..=5;

/// The first entry applied at one index, which every later one must match.
#[derive(Debug, Clone)]
struct FirstApplied {
    node: NodeId,
    term: u64,
    operation: Option<(Session, Command)>,
}

/// Checks the reports of every node in a run.
#[derive(Debug, Clone, Default)]
pub struct Safety {
    /// For each term, the first node that became leader in it.
    leaders: BTreeMap<u64, NodeId>,
    /// For each log index, the first entry a node applied there.
    entries: BTreeMap<u64, FirstApplied>,
    /// For each node, the operations its current state machine applied.
    effective: BTreeMap<NodeId, BTreeSet<Session>>,
    /// For each log index, the operation that took effect there, if one
    /// did. Every node applies the same entries in the same order, so
    /// this is the same for all of them.
    effective_at: BTreeMap<u64, Session>,
    /// For each node, the configuration it uses.
    used: BTreeMap<NodeId, Configuration>,
    /// The nodes that must know the members: those the cluster started with,
    /// and those that applied a configuration or installed a snapshot.
    informed: BTreeSet<NodeId>,
    /// The committed configurations, by the index of their entry. The one
    /// the cluster starts with is at 0.
    committed: BTreeMap<u64, Configuration>,
}

impl Safety {
    /// Creates a checker that has seen nothing.
    pub fn new() -> Self {
        Self::default()
    }

    /// `node` reports that it has `role` in `term`, at time `now`.
    pub fn role_changed(
        &mut self,
        now: u64,
        node: NodeId,
        role: Role,
        term: u64,
    ) -> Option<Violation> {
        if role != Role::Leader {
            return None;
        }
        let first = *self.leaders.entry(term).or_insert(node);
        (first != node).then(|| Violation {
            time: now,
            description: format!("two leaders in term {term}: node {first} and then node {node}"),
        })
    }

    /// `node` reports that it applied `entry`, at time `now`.
    pub fn applied(&mut self, now: u64, node: NodeId, entry: &Applied) -> Option<Violation> {
        if let Some(violation) = self.same_entry_everywhere(now, node, entry) {
            return Some(violation);
        }
        let (session, _) = entry.operation.as_ref()?;
        if !entry.effective {
            return None;
        }
        self.effective_at.insert(entry.index, *session);
        let fresh = self.effective.entry(node).or_default().insert(*session);
        (!fresh).then(|| Violation {
            time: now,
            description: format!(
                "operation applied twice: node {node} applied operation {} of client {} \
                 again at index {}",
                session.seq, session.client, entry.index
            ),
        })
    }

    /// `node` starts again after a crash, with a new, empty state machine.
    /// If it holds a snapshot, [`Safety::snapshot_restored`] follows.
    pub fn restarted(&mut self, node: NodeId) {
        self.effective.remove(&node);
    }

    /// `node`'s state machine becomes a snapshot of the entries up to
    /// `index`, loaded from its disk or installed from the leader: it holds
    /// exactly the operations that took effect up to there.
    pub fn snapshot_restored(&mut self, node: NodeId, index: u64) {
        let applied = self
            .effective_at
            .range(..=index)
            .map(|(_, session)| *session)
            .collect();
        self.effective.insert(node, applied);
    }

    /// The configuration `node` uses, if it ever reported one.
    pub fn configuration(&self, node: NodeId) -> Option<&Configuration> {
        self.used.get(&node)
    }

    /// `node` reports that `event` happened to `configuration`, set at
    /// `index`, at time `now`.
    pub fn configuration_event(
        &mut self,
        now: u64,
        node: NodeId,
        event: ConfigurationEvent,
        index: u64,
        configuration: &Configuration,
    ) -> Option<Violation> {
        let violation = |description| {
            Some(Violation {
                time: now,
                description,
            })
        };
        let new = members_text(configuration);
        if event == ConfigurationEvent::Saved {
            return if self.is_committed(index, configuration) {
                None
            } else {
                violation(format!(
                    "wrong members in a snapshot: node {node} saved {new} at index {index}"
                ))
            };
        }
        if event == ConfigurationEvent::Committed {
            self.informed.insert(node);
            let first = self
                .committed
                .entry(index)
                .or_insert_with(|| configuration.clone());
            if first != configuration {
                let first = members_text(first);
                return violation(format!(
                    "different members at index {index}: {first}, and {new} on node {node}"
                ));
            }
            return None;
        }

        // An empty configuration means that the node does not know the
        // members, or did not until now.
        let empty = Configuration::default();
        if *configuration == empty && self.informed.contains(&node) {
            return violation(format!(
                "members forgotten: node {node} no longer knows any"
            ));
        }
        let before = self.used.insert(node, configuration.clone());
        match event {
            ConfigurationEvent::Started => {
                if let Some(before) = before
                    && before != *configuration
                {
                    let before = members_text(&before);
                    return violation(format!(
                        "members lost in a restart: node {node} used {before} and now {new}"
                    ));
                }
                if index == 0 && *configuration != empty {
                    self.informed.insert(node);
                    self.committed
                        .entry(0)
                        .or_insert_with(|| configuration.clone());
                }
                return None;
            }
            ConfigurationEvent::Installed => {
                self.informed.insert(node);
                if !self.is_committed(index, configuration) {
                    return violation(format!(
                        "wrong members in a snapshot: node {node} installed {new} at index {index}"
                    ));
                }
            }
            _ => {
                let before = before.unwrap_or_default();
                if before != empty
                    && *configuration != empty
                    && changes(&before, configuration) != 1
                {
                    let before = members_text(&before);
                    return violation(format!(
                        "more than one change of members: node {node} went from {before} to {new}"
                    ));
                }
            }
        }
        if *configuration != empty && !VOTERS.contains(&configuration.voters.len()) {
            return violation(format!("wrong number of voters: node {node} uses {new}"));
        }
        None
    }

    /// Whether `configuration` is the one committed as of the entry at
    /// `index`.
    fn is_committed(&self, index: u64, configuration: &Configuration) -> bool {
        let committed = self.committed.range(..=index).next_back();
        committed.is_some_and(|(_, committed)| committed == configuration)
    }

    fn same_entry_everywhere(
        &mut self,
        now: u64,
        node: NodeId,
        entry: &Applied,
    ) -> Option<Violation> {
        let Some(first) = self.entries.get(&entry.index) else {
            self.entries.insert(
                entry.index,
                FirstApplied {
                    node,
                    term: entry.term,
                    operation: entry.operation.clone(),
                },
            );
            return None;
        };
        if first.term == entry.term && first.operation == entry.operation {
            return None;
        }
        Some(Violation {
            time: now,
            description: format!(
                "different entries at index {}: node {} applied {} and node {node} applied {}",
                entry.index,
                first.node,
                describe(first.term, &first.operation),
                describe(entry.term, &entry.operation),
            ),
        })
    }
}

/// How many nodes have another part in `b` than in `a`: voter, learner or
/// none.
fn changes(a: &Configuration, b: &Configuration) -> usize {
    let part = |c: &Configuration, n| (c.voters.contains(n), c.learners.contains(n));
    let nodes: BTreeSet<&NodeId> = [&a.voters, &a.learners, &b.voters, &b.learners]
        .into_iter()
        .flatten()
        .collect();
    nodes
        .into_iter()
        .filter(|n| part(a, n) != part(b, n))
        .count()
}

fn members_text(configuration: &Configuration) -> String {
    let Configuration {
        voters, learners, ..
    } = configuration;
    format!("voters {voters:?} and learners {learners:?}")
}

fn describe(term: u64, operation: &Option<(Session, Command)>) -> String {
    match operation {
        None => format!("an empty entry of term {term}"),
        Some((session, command)) => format!(
            "{} of term {term} (client {}, operation {})",
            command_text(command),
            session.client,
            session.seq
        ),
    }
}

fn command_text(command: &Command) -> String {
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    match command {
        Command::Put { key, value } => format!("put {} = \"{}\"", text(key), text(value)),
        Command::Get { key } => format!("get {}", text(key)),
        Command::Delete { key } => format!("delete {}", text(key)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(client: u64, seq: u64) -> Session {
        Session { client, seq }
    }

    fn put(key: &str, value: &str) -> Command {
        Command::Put {
            key: key.into(),
            value: value.into(),
        }
    }

    fn entry(index: u64, term: u64, op: Option<(Session, Command)>) -> Applied {
        Applied {
            index,
            term,
            operation: op,
            effective: true,
        }
    }

    #[test]
    fn one_leader_per_term_is_fine() {
        let mut s = Safety::new();
        assert_eq!(s.role_changed(1, 1, Role::Candidate, 1), None);
        assert_eq!(s.role_changed(2, 1, Role::Leader, 1), None);
        assert_eq!(s.role_changed(3, 1, Role::Leader, 1), None);
        assert_eq!(s.role_changed(4, 2, Role::Candidate, 1), None);
        assert_eq!(s.role_changed(5, 2, Role::Leader, 2), None);
        assert_eq!(s.role_changed(6, 1, Role::Follower, 2), None);
    }

    #[test]
    fn two_leaders_in_one_term_break_election_safety() {
        let mut s = Safety::new();
        assert_eq!(s.role_changed(1, 1, Role::Leader, 3), None);
        let violation = s.role_changed(7, 2, Role::Leader, 3).expect("two leaders");
        assert_eq!(violation.time, 7);
        assert_eq!(
            violation.description,
            "two leaders in term 3: node 1 and then node 2"
        );
    }

    #[test]
    fn the_same_entries_everywhere_are_fine() {
        let mut s = Safety::new();
        for node in 1..=3 {
            assert_eq!(s.applied(1, node, &entry(1, 1, None)), None);
            let op = Some((session(1, 1), put("x", "1")));
            assert_eq!(s.applied(2, node, &entry(2, 1, op)), None);
        }
    }

    #[test]
    fn different_entries_at_one_index_break_state_machine_safety() {
        let mut s = Safety::new();
        let a = Some((session(1, 1), put("x", "1")));
        let b = Some((session(2, 1), put("x", "2")));
        assert_eq!(s.applied(1, 1, &entry(5, 2, a.clone())), None);
        let violation = s.applied(9, 2, &entry(5, 2, b)).expect("divergence");
        assert_eq!(violation.time, 9);
        assert_eq!(
            violation.description,
            "different entries at index 5: node 1 applied put x = \"1\" of term 2 \
             (client 1, operation 1) and node 2 applied put x = \"2\" of term 2 \
             (client 2, operation 1)"
        );
        // The same operation in another term is a different entry too.
        assert!(s.applied(10, 3, &entry(5, 3, a)).is_some());
        assert!(s.applied(11, 3, &entry(5, 2, None)).is_some());
    }

    #[test]
    fn a_repeated_operation_that_takes_no_effect_is_fine() {
        let mut s = Safety::new();
        let op = Some((session(1, 4), put("x", "1")));
        assert_eq!(s.applied(1, 1, &entry(1, 1, op.clone())), None);
        let mut retry = entry(2, 1, op);
        retry.effective = false;
        assert_eq!(s.applied(2, 1, &retry), None);
    }

    #[test]
    fn an_operation_applied_twice_breaks_at_most_once() {
        let mut s = Safety::new();
        let op = Some((session(2, 4), put("x", "1")));
        assert_eq!(s.applied(1, 1, &entry(1, 1, op.clone())), None);
        let violation = s.applied(3, 1, &entry(2, 1, op)).expect("applied twice");
        assert_eq!(
            violation.description,
            "operation applied twice: node 1 applied operation 4 of client 2 again at index 2"
        );
    }

    #[test]
    fn a_restarted_node_applies_its_log_again() {
        let mut s = Safety::new();
        let op = Some((session(1, 1), put("x", "1")));
        assert_eq!(s.applied(1, 1, &entry(1, 1, op.clone())), None);
        // Another node applying the same operation is not a repeat.
        assert_eq!(s.applied(2, 2, &entry(1, 1, op.clone())), None);
        s.restarted(1);
        assert_eq!(s.applied(3, 1, &entry(1, 1, op)), None);
    }

    #[test]
    fn a_snapshot_holds_the_operations_it_covers() {
        let mut s = Safety::new();
        let first = Some((session(1, 1), put("x", "1")));
        let second = Some((session(1, 2), put("x", "2")));
        assert_eq!(s.applied(1, 1, &entry(1, 1, first.clone())), None);
        assert_eq!(s.applied(2, 1, &entry(2, 1, second.clone())), None);
        // Node 1 restarts from its snapshot up to index 1: applying the
        // first operation again is a repeat, the second is not.
        s.restarted(1);
        s.snapshot_restored(1, 1);
        assert!(s.applied(3, 1, &entry(3, 1, first.clone())).is_some());
        assert_eq!(s.applied(4, 1, &entry(2, 1, second.clone())), None);
        // Node 2 installs the leader's snapshot up to index 2.
        s.snapshot_restored(2, 2);
        assert!(s.applied(5, 2, &entry(4, 1, second)).is_some());
    }

    fn members(voters: &[NodeId], learners: &[NodeId]) -> Configuration {
        Configuration {
            learners: learners.iter().copied().collect(),
            ..Configuration::of_voters(voters.iter().copied())
        }
    }

    /// A checker that saw node 1 start with voters 1, 2 and 3, and what it
    /// says of one more event.
    fn after_start(event: ConfigurationEvent, index: u64, next: Configuration) -> Option<String> {
        let mut s = Safety::new();
        let first = members(&[1, 2, 3], &[]);
        let started = ConfigurationEvent::Started;
        assert_eq!(s.configuration_event(0, 1, started, 0, &first), None);
        s.configuration_event(5, 1, event, index, &next)
            .map(|violation| violation.description)
    }

    #[test]
    fn one_change_of_members_at_a_time_is_fine() {
        use ConfigurationEvent::{Adopted, Committed, Installed, Reverted, Saved, Started};
        let mut s = Safety::new();
        let steps = [
            (1, Started, 0, members(&[1, 2, 3], &[])),
            (1, Adopted, 5, members(&[1, 2, 3], &[4])),
            (1, Reverted, 0, members(&[1, 2, 3], &[])),
            (1, Adopted, 5, members(&[1, 2, 3], &[4])),
            (1, Committed, 5, members(&[1, 2, 3], &[4])),
            (1, Adopted, 7, members(&[1, 2, 3, 4], &[])),
            (1, Committed, 7, members(&[1, 2, 3, 4], &[])),
            (1, Adopted, 9, members(&[1, 3, 4], &[])),
            (1, Started, 9, members(&[1, 3, 4], &[])),
            // Node 4 joins knowing nothing, and node 2 skips two changes.
            (4, Started, 0, members(&[], &[])),
            (4, Adopted, 5, members(&[1, 2, 3], &[4])),
            (4, Reverted, 0, members(&[], &[])),
            (2, Started, 0, members(&[1, 2, 3], &[])),
            (2, Saved, 8, members(&[1, 2, 3, 4], &[])),
            (2, Installed, 8, members(&[1, 2, 3, 4], &[])),
            // A snapshot that ends before the change node 1 uses.
            (1, Saved, 6, members(&[1, 2, 3], &[4])),
        ];
        for (node, event, index, members) in steps {
            let violation = s.configuration_event(1, node, event, index, &members);
            assert_eq!(violation, None, "{event:?} at {index} on node {node}");
        }
    }

    #[test]
    fn two_changes_of_members_at_once_are_caught() {
        for next in [members(&[1, 2, 3, 4, 5], &[]), members(&[1, 2, 4], &[])] {
            let found = after_start(ConfigurationEvent::Adopted, 5, next).expect("two changes");
            assert!(found.starts_with("more than one change"), "{found}");
        }
        let same = after_start(ConfigurationEvent::Adopted, 5, members(&[1, 2, 3], &[]));
        assert!(same.is_some(), "a change that changes nothing");
    }

    #[test]
    fn too_few_voters_are_caught() {
        let found = after_start(ConfigurationEvent::Adopted, 5, members(&[1, 2], &[]));
        assert_eq!(
            found.as_deref(),
            Some("wrong number of voters: node 1 uses voters {1, 2} and learners {}")
        );
    }

    #[test]
    fn members_forgotten_in_a_restart_are_caught() {
        let next = members(&[1, 2, 3, 4], &[]);
        let found = after_start(ConfigurationEvent::Started, 0, next).expect("forgotten");
        assert!(found.starts_with("members lost in a restart"), "{found}");
    }

    #[test]
    fn a_node_that_knew_the_members_may_not_forget_them() {
        use ConfigurationEvent::{Adopted, Committed, Installed, Reverted, Started};
        let nobody = members(&[], &[]);
        for event in [Started, Reverted, Adopted, Installed] {
            let found = after_start(event, 0, nobody.clone()).expect("forgotten");
            assert!(found.starts_with("members forgotten"), "{event:?}: {found}");
        }
        // A node that joined knows them for good once it applied them.
        let mut s = Safety::new();
        let learner = members(&[1, 2, 3], &[4]);
        assert_eq!(s.configuration_event(1, 4, Started, 0, &nobody), None);
        assert_eq!(s.configuration_event(2, 4, Adopted, 5, &learner), None);
        assert_eq!(s.configuration_event(3, 4, Reverted, 0, &nobody), None);
        assert_eq!(s.configuration_event(4, 4, Adopted, 5, &learner), None);
        assert_eq!(s.configuration_event(5, 4, Committed, 5, &learner), None);
        assert!(s.configuration_event(6, 4, Reverted, 0, &nobody).is_some());
    }

    #[test]
    fn a_snapshot_with_the_wrong_members_is_caught() {
        for event in [ConfigurationEvent::Installed, ConfigurationEvent::Saved] {
            let found = after_start(event, 100, members(&[1, 2, 3, 4], &[]));
            assert!(found.is_some_and(|f| f.starts_with("wrong members in a snapshot")));
        }
    }

    #[test]
    fn a_snapshot_that_misses_a_change_is_caught() {
        use ConfigurationEvent::{Committed, Installed, Saved, Started};
        for event in [Saved, Installed] {
            let mut s = Safety::new();
            let three = members(&[1, 2, 3], &[]);
            for node in [1, 2] {
                assert_eq!(s.configuration_event(0, node, Started, 0, &three), None);
            }
            let learner = members(&[1, 2, 3], &[4]);
            assert_eq!(s.configuration_event(1, 1, Committed, 5, &learner), None);
            // Node 2 already used these members, but by entry 100 they changed.
            assert!(s.configuration_event(2, 2, event, 100, &three).is_some());
        }
    }

    #[test]
    fn different_members_at_one_index_are_caught() {
        let mut s = Safety::new();
        let committed = ConfigurationEvent::Committed;
        let (a, b) = (members(&[1, 2, 3], &[4]), members(&[1, 2, 3], &[5]));
        assert_eq!(s.configuration_event(1, 1, committed, 5, &a), None);
        assert!(s.configuration_event(2, 2, committed, 5, &b).is_some());
    }
}

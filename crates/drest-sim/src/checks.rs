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

use std::collections::{BTreeMap, BTreeSet};

use drest_core::{Applied, Command, NodeId, Role, Session};

use crate::history::Violation;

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
}

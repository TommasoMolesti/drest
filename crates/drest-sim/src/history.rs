//! What clients asked and what they were told, and the lost-write checker.

use std::collections::BTreeMap;

use drest_core::{Command, Error, NodeId, Response};

/// A moment in a run: the simulated time, plus the position of the event in
/// the order the simulator processed them, which breaks ties between events
/// at the same millisecond.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Stamp {
    /// Simulated time in milliseconds.
    pub time: u64,
    /// Position in processing order; strictly increasing.
    pub seq: u64,
}

/// One operation of one client, from the first request to the answer.
///
/// A client that times out sends the same operation to the next node, so
/// one operation may reach several nodes.
#[derive(Debug, Clone)]
pub struct Operation {
    /// The client that ran the operation.
    pub client: u64,
    /// What it asked for.
    pub command: Command,
    /// When it sent the first request.
    pub invoked: Stamp,
    /// The answer, if one arrived.
    pub completed: Option<Completion>,
}

/// The answer to an operation.
#[derive(Debug, Clone)]
pub struct Completion {
    /// When the client received it.
    pub at: Stamp,
    /// The node that answered.
    pub node: NodeId,
    /// What the node said.
    pub result: Result<Response, Error>,
}

/// A problem the checker found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Violation {
    /// Simulated time at which the problem became visible.
    pub time: u64,
    /// What went wrong, in words.
    pub description: String,
}

/// The history of a run, checked as it grows.
///
/// The checker reports a **lost write**: a `get` that returned something
/// other than `v`, although a `put` of `v` on the same key was confirmed
/// before the `get` was sent, and no other `put` or `delete` on that key was
/// sent before the `get` was answered, except ones that had already been
/// answered before that `put` was sent. A linearizable store never triggers
/// it: the confirmed `put` is then the last write to the key, whatever order
/// the store picks for operations that overlap in time.
#[derive(Debug, Clone, Default)]
pub struct History {
    operations: Vec<Operation>,
    /// For each key, the `put` and `delete` operations on it, in the order
    /// they were sent.
    writes: BTreeMap<Vec<u8>, Vec<usize>>,
    violations: Vec<Violation>,
}

impl History {
    /// Creates an empty history.
    pub fn new() -> Self {
        Self::default()
    }

    /// Records that `client` sent `command` at `at`, and returns the
    /// operation's index.
    pub fn invoke(&mut self, client: u64, command: Command, at: Stamp) -> usize {
        let index = self.operations.len();
        if !matches!(command, Command::Get { .. }) {
            self.writes
                .entry(command.key().to_vec())
                .or_default()
                .push(index);
        }
        self.operations.push(Operation {
            client,
            command,
            invoked: at,
            completed: None,
        });
        index
    }

    /// Records the answer to operation `index` and checks it. Returns the
    /// violation it reveals, if any; it is also kept in
    /// [`History::violations`].
    ///
    /// # Panics
    ///
    /// If the operation does not exist or already has an answer.
    pub fn complete(
        &mut self,
        index: usize,
        at: Stamp,
        node: NodeId,
        result: Result<Response, Error>,
    ) -> Option<Violation> {
        let operation = &mut self.operations[index];
        assert!(
            operation.completed.is_none(),
            "operation {index} answered twice"
        );
        operation.completed = Some(Completion { at, node, result });
        let violation = self.check_read(index)?;
        self.violations.push(violation.clone());
        Some(violation)
    }

    /// Every operation, in the order clients sent them.
    pub fn operations(&self) -> &[Operation] {
        &self.operations
    }

    /// Every violation found so far, in the order they were found.
    pub fn violations(&self) -> &[Violation] {
        &self.violations
    }

    fn check_read(&self, index: usize) -> Option<Violation> {
        let read = &self.operations[index];
        let Command::Get { key } = &read.command else {
            return None;
        };
        let answer = read.completed.as_ref()?;
        let Ok(Response::Value(got)) = &answer.result else {
            return None;
        };

        // The confirmed put must be the last write sent, since any write
        // sent after it would count as one that could have replaced it.
        let writes = self.writes.get(key)?;
        let (&last, earlier) = writes.split_last()?;
        let put = &self.operations[last];
        let Command::Put { value, .. } = &put.command else {
            return None;
        };
        let confirmed = put.completed.as_ref()?;
        if confirmed.result != Ok(Response::Ok) || confirmed.at >= read.invoked {
            return None;
        }
        let all_done_before = earlier.iter().all(|&w| {
            self.operations[w]
                .completed
                .as_ref()
                .is_some_and(|c| c.at < put.invoked)
        });
        if !all_done_before || got.as_deref() == Some(value.as_slice()) {
            return None;
        }

        let key = String::from_utf8_lossy(key);
        let got = match got {
            Some(v) => format!("\"{}\"", String::from_utf8_lossy(v)),
            None => "nothing".to_string(),
        };
        Some(Violation {
            time: answer.at.time,
            description: format!(
                "lost write: get {key} answered by node {} at {} ms returned {got}, \
                 but put {key} = \"{}\" was confirmed by node {} at {} ms \
                 and nothing else changed {key} since",
                answer.node,
                answer.at.time,
                String::from_utf8_lossy(value),
                confirmed.node,
                confirmed.at.time,
            ),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(key: &str, value: &str) -> Command {
        Command::Put {
            key: key.into(),
            value: value.into(),
        }
    }

    fn get(key: &str) -> Command {
        Command::Get { key: key.into() }
    }

    fn delete(key: &str) -> Command {
        Command::Delete { key: key.into() }
    }

    fn value(v: Option<&str>) -> Result<Response, Error> {
        Ok(Response::Value(v.map(Into::into)))
    }

    /// Builds histories by hand, one event per step of time.
    struct Script {
        history: History,
        step: u64,
    }

    impl Script {
        fn new() -> Self {
            Self {
                history: History::new(),
                step: 0,
            }
        }

        fn now(&mut self) -> Stamp {
            self.step += 1;
            Stamp {
                time: self.step,
                seq: self.step,
            }
        }

        fn send(&mut self, command: Command) -> usize {
            let at = self.now();
            self.history.invoke(0, command, at)
        }

        fn answer(&mut self, op: usize, result: Result<Response, Error>) -> Option<Violation> {
            let at = self.now();
            self.history.complete(op, at, 1, result)
        }

        fn ok(&mut self, command: Command) {
            let op = self.send(command);
            let result = match self.history.operations()[op].command {
                Command::Delete { .. } => Ok(Response::Deleted(true)),
                _ => Ok(Response::Ok),
            };
            assert_eq!(self.answer(op, result), None);
        }

        fn read(&mut self, key: &str, got: Option<&str>) -> Option<Violation> {
            let op = self.send(get(key));
            self.answer(op, value(got))
        }
    }

    #[test]
    fn a_read_that_misses_a_confirmed_put_is_a_lost_write() {
        let mut s = Script::new();
        s.ok(put("x", "1"));
        let violation = s.read("x", None).expect("lost write");
        assert!(violation.description.starts_with("lost write: get x"));
        assert_eq!(s.history.violations(), [violation]);
    }

    #[test]
    fn a_read_of_an_older_value_is_a_lost_write() {
        let mut s = Script::new();
        s.ok(put("x", "1"));
        s.ok(put("x", "2"));
        assert!(s.read("x", Some("1")).is_some());
    }

    #[test]
    fn a_read_that_sees_the_confirmed_put_is_fine() {
        let mut s = Script::new();
        s.ok(put("x", "1"));
        s.ok(put("x", "2"));
        assert_eq!(s.read("x", Some("2")), None);
        assert_eq!(s.read("y", None), None);
        assert!(s.history.violations().is_empty());
    }

    #[test]
    fn a_write_overlapping_the_read_excuses_it() {
        let mut s = Script::new();
        s.ok(put("x", "1"));
        let read = s.send(get("x"));
        let _pending = s.send(delete("x"));
        assert_eq!(s.answer(read, value(None)), None);
    }

    #[test]
    fn a_write_that_never_got_an_answer_excuses_later_reads() {
        let mut s = Script::new();
        let _lost = s.send(put("x", "1"));
        s.ok(put("x", "2"));
        assert_eq!(s.read("x", Some("1")), None);
    }

    #[test]
    fn a_put_that_overlaps_the_read_is_not_yet_confirmed() {
        let mut s = Script::new();
        let write = s.send(put("x", "1"));
        let read = s.send(get("x"));
        assert_eq!(s.answer(write, Ok(Response::Ok)), None);
        assert_eq!(s.answer(read, value(None)), None);
    }

    #[test]
    fn a_failed_put_proves_nothing() {
        let mut s = Script::new();
        let write = s.send(put("x", "1"));
        assert_eq!(s.answer(write, Err(Error::EmptyKey)), None);
        assert_eq!(s.read("x", None), None);
    }

    #[test]
    fn a_confirmed_delete_is_not_checked() {
        let mut s = Script::new();
        s.ok(put("x", "1"));
        s.ok(delete("x"));
        assert_eq!(s.read("x", Some("1")), None);
    }
}

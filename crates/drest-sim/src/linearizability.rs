//! The linearizability checker.
//!
//! A history is **linearizable** if every operation can be placed at one
//! instant between the moment its client sent it and the moment the client
//! got the answer, so that the answers are those of a single key-value map
//! applying the operations one at a time in that order (Herlihy and Wing,
//! 1990). Every operation touches one key, and a history is linearizable
//! exactly when the operations on each key are, so [`check`] looks at each
//! key on its own.
//!
//! The search is the one of Wing and Gong with the cache of Lowe ("WGL", as
//! in the Knossos and Porcupine checkers). The calls and answers of a key's
//! operations form one list in time order. Going down the list, the search
//! tries to place each operation whose call it meets; placing it takes its
//! call and its answer out of the list and starts again from the top. Meeting
//! an answer whose operation has not been placed means the last choice was
//! wrong: the search undoes it and tries the next call after it. Pairs of
//! (operations placed, value of the key) already explored are remembered and
//! not explored again, which keeps the search fast on real histories.
//!
//! An operation refused as invalid (an empty key, a key or value too
//! large) took no effect and is left out. One that never got an answer, or
//! got another error, may have taken effect or not: it has no answer in the list, so the search may place it
//! at any instant after its call, or never. Its own answer, if any, is not
//! checked.

use std::collections::{BTreeMap, BTreeSet};

use drest_core::{Command, Error, Response};

use crate::history::{Operation, Stamp, Violation};

/// Checks that the operations on each key are linearizable, and returns
/// one violation per key that is not, in key order.
pub fn check(operations: &[Operation]) -> Vec<Violation> {
    let mut by_key: BTreeMap<&[u8], Vec<&Operation>> = BTreeMap::new();
    for operation in operations {
        by_key
            .entry(operation.command.key())
            .or_default()
            .push(operation);
    }
    by_key
        .into_iter()
        .filter_map(|(key, operations)| check_key(key, &operations))
        .collect()
}

/// What the search knows about one operation.
#[derive(Debug, Clone)]
struct Op {
    command: Command,
    invoked: Stamp,
    /// When the answer arrived and what it was, if it is one the search
    /// must explain: a successful answer.
    answered: Option<(Stamp, Response)>,
}

fn ops_of(operations: &[&Operation]) -> Vec<Op> {
    operations
        .iter()
        .filter_map(|operation| {
            let answered = match operation.completed.as_ref().map(|c| (c.at, &c.result)) {
                Some((at, Ok(response))) => Some((at, response.clone())),
                // Refused before it reached any state: it took no effect.
                Some((
                    _,
                    Err(Error::EmptyKey | Error::KeyTooLong { .. } | Error::ValueTooLarge { .. }),
                )) => return None,
                Some((_, Err(_))) | None => None,
            };
            // A read with no answer to explain changes nothing.
            if answered.is_none() && matches!(operation.command, Command::Get { .. }) {
                return None;
            }
            Some(Op {
                command: operation.command.clone(),
                invoked: operation.invoked,
                answered,
            })
        })
        .collect()
}

fn check_key(key: &[u8], operations: &[&Operation]) -> Option<Violation> {
    let ops = ops_of(operations);
    if linearizable(&ops, None) {
        return None;
    }
    // Find the first answer that no order explains: the smallest time `t`
    // such that the history cut at `t`, with later answers unknown, is
    // already not linearizable. Cutting earlier only removes constraints,
    // so the answer is found by bisection over the answer times.
    let mut times: Vec<Stamp> = ops
        .iter()
        .filter_map(|op| op.answered.as_ref().map(|a| a.0))
        .collect();
    times.sort();
    let (mut low, mut high) = (0, times.len() - 1);
    while low < high {
        let middle = (low + high) / 2;
        if linearizable(&ops, Some(times[middle])) {
            low = middle + 1;
        } else {
            high = middle;
        }
    }
    let cut = times[low];
    Some(describe(key, &ops, cut))
}

/// Whether `ops` are linearizable when answers after `cut`, if given, are
/// treated as unknown.
fn linearizable(ops: &[Op], cut: Option<Stamp>) -> bool {
    fn known(op: &Op, cut: Option<Stamp>) -> Option<&(Stamp, Response)> {
        match (&op.answered, cut) {
            (Some((at, _)), Some(cut)) if *at > cut => None,
            (answered, _) => answered.as_ref(),
        }
    }
    let ops: Vec<(&Op, Option<&(Stamp, Response)>)> = ops
        .iter()
        // Operations sent after the cut have no known answer, so they could
        // only be left out; dropping them just saves work.
        .filter(|op| cut.is_none_or(|cut| op.invoked <= cut))
        .map(|op| (op, known(op, cut)))
        .collect();
    Search::new(&ops).run()
}

/// An entry of the list of calls and answers.
#[derive(Debug, Clone, Copy)]
struct Entry {
    op: usize,
    /// For a call, the list position of the operation's answer, if it has
    /// one; for an answer, `None`.
    answer: Option<usize>,
    is_call: bool,
}

struct Search<'a> {
    ops: Vec<(&'a Command, Option<&'a Response>)>,
    entries: Vec<Entry>,
    /// Doubly linked list over `entries`; index `entries.len()` is the head
    /// sentinel.
    next: Vec<usize>,
    prev: Vec<usize>,
    /// Values of the key seen in the operations, as small numbers, so that
    /// cache entries stay small.
    values: BTreeMap<&'a [u8], u32>,
    /// Answers still to explain.
    unexplained: usize,
}

/// The value of the key: absent, or the value with that number.
type State = Option<u32>;

impl<'a> Search<'a> {
    fn new(ops: &[(&'a Op, Option<&'a (Stamp, Response)>)]) -> Self {
        let mut events: Vec<(Stamp, usize, bool)> = Vec::new();
        for (index, (op, answered)) in ops.iter().enumerate() {
            events.push((op.invoked, index, true));
            if let Some((at, _)) = answered {
                events.push((*at, index, false));
            }
        }
        events.sort();
        let mut position = vec![0; ops.len()];
        for (at, &(_, op, is_call)) in events.iter().enumerate() {
            if !is_call {
                position[op] = at;
            }
        }
        let entries: Vec<Entry> = events
            .iter()
            .map(|&(_, op, is_call)| Entry {
                op,
                answer: (is_call && ops[op].1.is_some()).then(|| position[op]),
                is_call,
            })
            .collect();
        let head = entries.len();
        let next = (0..=head)
            .map(|i| if i == head { 0 } else { i + 1 })
            .collect();
        let prev = (0..=head)
            .map(|i| if i == 0 { head } else { i.wrapping_sub(1) })
            .collect();
        let mut values = BTreeMap::new();
        for (op, _) in ops {
            if let Command::Put { value, .. } = &op.command {
                let id = values.len() as u32;
                values.entry(value.as_slice()).or_insert(id);
            }
        }
        let mut search = Self {
            ops: ops
                .iter()
                .map(|(op, answered)| (&op.command, answered.map(|(_, r)| r)))
                .collect(),
            unexplained: ops.iter().filter(|(_, a)| a.is_some()).count(),
            entries,
            next,
            prev,
            values,
        };
        // The list's last entry links back to the head.
        let last = search.entries.len().checked_sub(1);
        if let Some(last) = last {
            search.next[last] = head;
        } else {
            search.next[head] = head;
        }
        search
    }

    fn head(&self) -> usize {
        self.entries.len()
    }

    /// Applies operation `op` to `state`, if its answer, when it must be
    /// explained, matches.
    fn step(&self, op: usize, state: State) -> Option<State> {
        let (command, answer) = self.ops[op];
        let (after, response) = match command {
            Command::Put { value, .. } => (Some(self.values[value.as_slice()]), Response::Ok),
            Command::Delete { .. } => (None, Response::Deleted(state.is_some())),
            Command::Get { .. } => {
                let Some(answer) = answer else {
                    return Some(state);
                };
                let matches = match answer {
                    Response::Value(None) => state.is_none(),
                    Response::Value(Some(v)) => self
                        .values
                        .get(v.as_slice())
                        .is_some_and(|&id| state == Some(id)),
                    _ => false,
                };
                return matches.then_some(state);
            }
        };
        match answer {
            Some(answer) if *answer != response => None,
            _ => Some(after),
        }
    }

    fn lift(&mut self, at: usize) {
        let (p, n) = (self.prev[at], self.next[at]);
        self.next[p] = n;
        self.prev[n] = p;
    }

    fn unlift(&mut self, at: usize) {
        let (p, n) = (self.prev[at], self.next[at]);
        self.next[p] = at;
        self.prev[n] = at;
    }

    fn run(mut self) -> bool {
        let head = self.head();
        let words = self.ops.len().div_ceil(64);
        let mut placed = vec![0u64; words];
        let mut state: State = None;
        let mut cache: BTreeSet<(Vec<u64>, State)> = BTreeSet::new();
        // Choices made: the call entry and the state before it.
        let mut stack: Vec<(usize, State)> = Vec::new();
        let mut at = self.next[head];
        loop {
            if self.unexplained == 0 {
                return true;
            }
            // While answers remain to explain, one of them is met before
            // the end of the list: the answer of an operation not yet placed
            // is still in it, after that operation's call.
            assert_ne!(at, head, "an answer is always met before the end");
            let entry = self.entries[at];
            if entry.is_call {
                if let Some(after) = self.step(entry.op, state) {
                    let mut with = placed.clone();
                    with[entry.op / 64] |= 1 << (entry.op % 64);
                    if cache.insert((with.clone(), after)) {
                        stack.push((at, state));
                        placed = with;
                        state = after;
                        self.lift(at);
                        if let Some(answer) = entry.answer {
                            self.lift(answer);
                            self.unexplained -= 1;
                        }
                        at = self.next[head];
                        continue;
                    }
                }
                at = self.next[at];
            } else {
                // An answer whose operation is not placed yet.
                match self.backtrack(&mut stack, &mut placed, &mut state) {
                    Some(resume) => at = resume,
                    None => return false,
                }
            }
        }
    }

    /// Undoes the last choice and returns the entry to try after it.
    fn backtrack(
        &mut self,
        stack: &mut Vec<(usize, State)>,
        placed: &mut [u64],
        state: &mut State,
    ) -> Option<usize> {
        let (at, before) = stack.pop()?;
        let entry = self.entries[at];
        placed[entry.op / 64] &= !(1 << (entry.op % 64));
        *state = before;
        if let Some(answer) = entry.answer {
            self.unlift(answer);
            self.unexplained += 1;
        }
        self.unlift(at);
        Some(self.next[at])
    }
}

fn describe(key: &[u8], ops: &[Op], cut: Stamp) -> Violation {
    let key_text = String::from_utf8_lossy(key);
    // The answer at `cut`, and the operations that overlap it or are the
    // last few before it.
    let culprit = ops
        .iter()
        .position(|op| op.answered.as_ref().is_some_and(|a| a.0 == cut))
        .expect("the cut is an answer time");
    let start = ops[culprit].invoked;
    let mut shown: Vec<usize> = (0..ops.len())
        .filter(|&i| {
            let op = &ops[i];
            op.invoked <= cut && op.answered.as_ref().is_none_or(|a| a.0 >= start)
        })
        .collect();
    let before: Vec<usize> = (0..ops.len())
        .filter(|&i| ops[i].answered.as_ref().is_some_and(|a| a.0 < start))
        .collect();
    shown.extend(before.iter().rev().take(3));
    shown.sort_by_key(|&i| ops[i].invoked);
    shown.dedup();
    let list: Vec<String> = shown.iter().map(|&i| op_text(&ops[i])).collect();
    Violation {
        time: cut.time,
        description: format!(
            "not linearizable: on key {key_text}, no order of the operations explains {}; \
             the operations around it: {}",
            op_text(&ops[culprit]),
            list.join("; ")
        ),
    }
}

fn op_text(op: &Op) -> String {
    let what = match &op.command {
        Command::Put { value, .. } => format!("put \"{}\"", String::from_utf8_lossy(value)),
        Command::Get { .. } => "get".to_string(),
        Command::Delete { .. } => "delete".to_string(),
    };
    match &op.answered {
        Some((at, response)) => {
            let answer = match response {
                Response::Ok => "ok".to_string(),
                Response::Value(Some(v)) => format!("\"{}\"", String::from_utf8_lossy(v)),
                Response::Value(None) => "nothing".to_string(),
                Response::Deleted(existed) => format!("existed: {existed}"),
            };
            format!(
                "{what} from {} to {} ms → {answer}",
                op.invoked.time, at.time
            )
        }
        None => format!("{what} from {} ms, no answer", op.invoked.time),
    }
}

#[cfg(test)]
mod tests {
    use drest_core::Error;

    use super::*;
    use crate::history::Completion;

    /// An operation sent at `from` and answered at `to` with `answer`, or
    /// never answered.
    fn op(
        command: Command,
        from: u64,
        answer: Option<(u64, Result<Response, Error>)>,
    ) -> Operation {
        Operation {
            client: 0,
            command,
            invoked: Stamp {
                time: from,
                seq: from * 2,
            },
            completed: answer.map(|(to, result)| Completion {
                at: Stamp {
                    time: to,
                    seq: to * 2 + 1,
                },
                node: 1,
                result,
            }),
        }
    }

    fn put(value: &str, from: u64, to: u64) -> Operation {
        op(
            Command::Put {
                key: b"k".to_vec(),
                value: value.into(),
            },
            from,
            Some((to, Ok(Response::Ok))),
        )
    }

    fn get(got: Option<&str>, from: u64, to: u64) -> Operation {
        op(
            Command::Get { key: b"k".to_vec() },
            from,
            Some((to, Ok(Response::Value(got.map(|v| v.as_bytes().to_vec()))))),
        )
    }

    fn delete(existed: bool, from: u64, to: u64) -> Operation {
        op(
            Command::Delete { key: b"k".to_vec() },
            from,
            Some((to, Ok(Response::Deleted(existed)))),
        )
    }

    fn unanswered_put(value: &str, from: u64) -> Operation {
        op(
            Command::Put {
                key: b"k".to_vec(),
                value: value.into(),
            },
            from,
            None,
        )
    }

    fn ok(history: &[Operation]) -> bool {
        check(history).is_empty()
    }

    #[test]
    fn an_empty_history_is_linearizable() {
        assert!(ok(&[]));
    }

    #[test]
    fn sequential_operations_must_follow_the_map() {
        assert!(ok(&[
            get(None, 0, 1),
            put("a", 2, 3),
            get(Some("a"), 4, 5),
            delete(true, 6, 7),
            get(None, 8, 9)
        ]));
        assert!(!ok(&[put("a", 0, 1), get(None, 2, 3)]));
        assert!(!ok(&[put("a", 0, 1), delete(false, 2, 3)]));
        assert!(!ok(&[delete(true, 0, 1)]));
    }

    #[test]
    fn overlapping_writes_may_take_either_order() {
        // Two puts overlap; reads after both may see either, but all later
        // reads must agree.
        assert!(ok(&[
            put("a", 0, 10),
            put("b", 1, 9),
            get(Some("a"), 11, 12),
            get(Some("a"), 13, 14)
        ]));
        assert!(ok(&[
            put("a", 0, 10),
            put("b", 1, 9),
            get(Some("b"), 11, 12)
        ]));
        assert!(!ok(&[
            put("a", 0, 10),
            put("b", 1, 9),
            get(Some("a"), 11, 12),
            get(Some("b"), 13, 14)
        ]));
    }

    #[test]
    fn a_read_overlapping_a_write_may_see_before_or_after() {
        assert!(ok(&[
            put("a", 0, 1),
            put("b", 2, 10),
            get(Some("a"), 3, 4),
            get(Some("b"), 5, 6)
        ]));
        // Once a read saw the new value, a later read may not see the old one.
        assert!(!ok(&[
            put("a", 0, 1),
            put("b", 2, 10),
            get(Some("b"), 3, 4),
            get(Some("a"), 5, 6)
        ]));
    }

    #[test]
    fn an_unanswered_write_may_take_effect_at_any_later_time_or_never() {
        assert!(ok(&[
            put("a", 0, 1),
            unanswered_put("b", 2),
            get(Some("a"), 3, 4)
        ]));
        assert!(ok(&[
            put("a", 0, 1),
            unanswered_put("b", 2),
            get(Some("b"), 100, 101)
        ]));
        assert!(ok(&[
            put("a", 0, 1),
            unanswered_put("b", 2),
            get(Some("b"), 3, 4),
            get(Some("b"), 100, 101)
        ]));
        // But it cannot take effect twice, nor before it was sent.
        assert!(!ok(&[
            put("a", 0, 1),
            unanswered_put("b", 2),
            get(Some("b"), 3, 4),
            get(Some("a"), 5, 6)
        ]));
        assert!(!ok(&[
            put("a", 0, 1),
            get(Some("b"), 2, 3),
            unanswered_put("b", 4)
        ]));
    }

    #[test]
    fn a_failure_counts_as_no_answer() {
        let failed = op(
            Command::Put {
                key: b"k".to_vec(),
                value: b"b".to_vec(),
            },
            2,
            Some((3, Err(Error::Storage(std::io::Error::other("disk").into())))),
        );
        assert!(ok(&[put("a", 0, 1), failed.clone(), get(Some("b"), 4, 5)]));
        assert!(ok(&[put("a", 0, 1), failed, get(Some("a"), 4, 5)]));
    }

    #[test]
    fn a_write_refused_as_invalid_takes_no_effect() {
        for error in [
            Error::EmptyKey,
            Error::KeyTooLong { len: 1 },
            Error::ValueTooLarge { len: 1 },
        ] {
            let refused = op(
                Command::Put {
                    key: b"k".to_vec(),
                    value: b"b".to_vec(),
                },
                2,
                Some((3, Err(error))),
            );
            assert!(ok(&[put("a", 0, 1), refused.clone(), get(Some("a"), 4, 5)]));
            assert!(!ok(&[put("a", 0, 1), refused, get(Some("b"), 4, 5)]));
        }
    }

    #[test]
    fn a_stale_read_is_caught() {
        // An old leader answers a read with the value before a confirmed
        // write.
        let history = [put("a", 0, 1), put("b", 2, 3), get(Some("a"), 4, 5)];
        let violations = check(&history);
        assert_eq!(violations.len(), 1);
        assert_eq!(violations[0].time, 5);
        assert!(
            violations[0]
                .description
                .starts_with("not linearizable: on key k")
        );
        assert!(
            violations[0]
                .description
                .contains("get from 4 to 5 ms → \"a\"")
        );
    }

    #[test]
    fn a_read_of_a_value_never_written_is_caught() {
        assert!(!ok(&[put("a", 0, 1), get(Some("z"), 2, 3)]));
        assert!(!ok(&[get(Some("z"), 0, 3)]));
    }

    #[test]
    fn keys_are_checked_on_their_own() {
        let other = op(
            Command::Put {
                key: b"other".to_vec(),
                value: b"b".to_vec(),
            },
            0,
            Some((1, Ok(Response::Ok))),
        );
        assert!(ok(&[put("a", 0, 1), other.clone(), get(Some("a"), 2, 3)]));
        let violations = check(&[other, put("a", 0, 1), get(Some("b"), 2, 3)]);
        assert_eq!(violations.len(), 1);
        assert!(violations[0].description.contains("on key k"));
    }

    #[test]
    fn the_violation_points_at_the_first_answer_no_order_explains() {
        // The history goes wrong at the read answered at 5; the read at 9
        // is fine on its own.
        let history = [
            put("a", 0, 1),
            put("b", 2, 3),
            get(Some("a"), 4, 5),
            get(Some("b"), 8, 9),
        ];
        assert_eq!(check(&history)[0].time, 5);
    }

    #[test]
    fn long_concurrent_histories_finish() {
        // 300 operations, ten at a time overlapping, all consistent.
        let mut history = Vec::new();
        for round in 0..30u64 {
            let base = round * 100;
            for i in 0..9u64 {
                history.push(put(&format!("v{round}-{i}"), base + i, base + 50 + i));
            }
            history.push(get(Some(&format!("v{round}-8")), base + 60, base + 70));
        }
        assert!(ok(&history));
    }
}

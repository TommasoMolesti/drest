//! Oracle 1 and 2 of milestone 1: the state machine behaves exactly like a
//! plain `BTreeMap`, and it is deterministic.
//!
//! These tests are owned by the maintainer (ADR 2); do not weaken them.

use std::collections::BTreeMap;

use drest_core::{Command, Error, Response, StateMachine};
use drest_storage::MemStorage;
use proptest::prelude::*;

/// Sequences per run; each holds up to `MAX_COMMANDS` commands.
const CASES: u32 = 2_000;
const MAX_COMMANDS: usize = 1_000;

/// A deliberately small key space, so that sequences often overwrite,
/// read back and delete the same keys.
fn key() -> impl Strategy<Value = Vec<u8>> {
    prop_oneof![
        90 => prop::sample::select(vec![
            b"a".to_vec(), b"b".to_vec(), b"c".to_vec(), b"d".to_vec(),
            b"ab".to_vec(), b"ba".to_vec(), vec![0], vec![255, 0, 1],
        ]),
        5 => Just(Vec::new()),
        5 => Just(vec![b'k'; 1025]),
    ]
}

fn value() -> impl Strategy<Value = Vec<u8>> {
    prop_oneof![
        999 => prop::collection::vec(any::<u8>(), 0..8),
        1 => Just(vec![b'v'; 1024 * 1024 + 1]),
    ]
}

fn command() -> impl Strategy<Value = Command> {
    prop_oneof![
        (key(), value()).prop_map(|(key, value)| Command::Put { key, value }),
        key().prop_map(|key| Command::Get { key }),
        key().prop_map(|key| Command::Delete { key }),
    ]
}

fn commands() -> impl Strategy<Value = Vec<Command>> {
    prop::collection::vec(command(), 0..=MAX_COMMANDS)
}

/// The reference: the specification written directly against a `BTreeMap`,
/// without using any code from `drest-core`'s state machine.
fn reference(map: &mut BTreeMap<Vec<u8>, Vec<u8>>, command: &Command) -> Result<Response, Error> {
    let key = match command {
        Command::Put { key, .. } | Command::Get { key } | Command::Delete { key } => key,
    };
    if key.is_empty() {
        return Err(Error::EmptyKey);
    }
    if key.len() > 1024 {
        return Err(Error::KeyTooLong { len: key.len() });
    }
    Ok(match command {
        Command::Put { key, value } => {
            if value.len() > 1024 * 1024 {
                return Err(Error::ValueTooLarge { len: value.len() });
            }
            map.insert(key.clone(), value.clone());
            Response::Ok
        }
        Command::Get { key } => Response::Value(map.get(key).cloned()),
        Command::Delete { key } => Response::Deleted(map.remove(key).is_some()),
    })
}

fn contents(machine: &StateMachine<MemStorage>) -> Vec<(Vec<u8>, Vec<u8>)> {
    machine
        .storage()
        .iter()
        .map(|(key, value)| (key.to_vec(), value.to_vec()))
        .collect()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(CASES))]

    #[test]
    fn matches_a_btreemap(commands in commands()) {
        let mut machine = StateMachine::new(MemStorage::new());
        let mut model = BTreeMap::new();

        for (index, command) in commands.into_iter().enumerate() {
            let expected = reference(&mut model, &command);
            let actual = machine.apply(command);
            prop_assert_eq!(actual, expected, "command {} gave a different result", index);
        }

        let expected: Vec<_> = model.into_iter().collect();
        prop_assert_eq!(contents(&machine), expected);
    }

    #[test]
    fn is_deterministic(commands in commands()) {
        let mut first = StateMachine::new(MemStorage::new());
        let mut second = StateMachine::new(MemStorage::new());

        for command in commands {
            prop_assert_eq!(first.apply(command.clone()), second.apply(command));
        }

        prop_assert_eq!(contents(&first), contents(&second));
    }
}

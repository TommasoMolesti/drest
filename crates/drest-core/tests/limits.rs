//! Oracle 3 of milestone 1: key and value limits, and no change on error.
//!
//! These tests are owned by the maintainer (ADR 2); do not weaken them.

use drest_core::{Command, Error, MAX_KEY_LEN, MAX_VALUE_LEN, Response, StateMachine};
use drest_storage::MemStorage;

fn machine_with_x() -> StateMachine<MemStorage> {
    let mut machine = StateMachine::new(MemStorage::new());
    let put = Command::Put {
        key: b"x".to_vec(),
        value: b"1".to_vec(),
    };
    assert_eq!(machine.apply(put), Ok(Response::Ok));
    machine
}

fn assert_unchanged(machine: &StateMachine<MemStorage>) {
    let entries: Vec<_> = machine.storage().iter().collect();
    assert_eq!(entries, [(&b"x"[..], &b"1"[..])]);
}

#[test]
fn limits_match_the_specification() {
    assert_eq!(MAX_KEY_LEN, 1024);
    assert_eq!(MAX_VALUE_LEN, 1024 * 1024);
}

#[test]
fn empty_key_is_rejected_by_every_command() {
    let mut machine = machine_with_x();
    for command in [
        Command::Put {
            key: vec![],
            value: b"v".to_vec(),
        },
        Command::Get { key: vec![] },
        Command::Delete { key: vec![] },
    ] {
        assert_eq!(machine.apply(command), Err(Error::EmptyKey));
    }
    assert_unchanged(&machine);
}

#[test]
fn one_byte_key_is_accepted() {
    let mut machine = StateMachine::new(MemStorage::new());
    let put = Command::Put {
        key: vec![7],
        value: b"v".to_vec(),
    };
    assert_eq!(machine.apply(put), Ok(Response::Ok));
    assert_eq!(
        machine.apply(Command::Get { key: vec![7] }),
        Ok(Response::Value(Some(b"v".to_vec())))
    );
}

#[test]
fn key_of_1024_bytes_is_accepted() {
    let mut machine = StateMachine::new(MemStorage::new());
    let key = vec![b'k'; 1024];
    let put = Command::Put {
        key: key.clone(),
        value: b"v".to_vec(),
    };
    assert_eq!(machine.apply(put), Ok(Response::Ok));
    assert_eq!(
        machine.apply(Command::Delete { key }),
        Ok(Response::Deleted(true))
    );
}

#[test]
fn key_of_1025_bytes_is_rejected_by_every_command() {
    let mut machine = machine_with_x();
    let key = vec![b'k'; 1025];
    for command in [
        Command::Put {
            key: key.clone(),
            value: b"v".to_vec(),
        },
        Command::Get { key: key.clone() },
        Command::Delete { key: key.clone() },
    ] {
        assert_eq!(machine.apply(command), Err(Error::KeyTooLong { len: 1025 }));
    }
    assert_unchanged(&machine);
}

#[test]
fn empty_value_is_accepted() {
    let mut machine = StateMachine::new(MemStorage::new());
    let put = Command::Put {
        key: b"x".to_vec(),
        value: vec![],
    };
    assert_eq!(machine.apply(put), Ok(Response::Ok));
    assert_eq!(
        machine.apply(Command::Get { key: b"x".to_vec() }),
        Ok(Response::Value(Some(vec![])))
    );
}

#[test]
fn value_of_1_mib_is_accepted() {
    let mut machine = StateMachine::new(MemStorage::new());
    let value = vec![b'v'; 1024 * 1024];
    let put = Command::Put {
        key: b"x".to_vec(),
        value: value.clone(),
    };
    assert_eq!(machine.apply(put), Ok(Response::Ok));
    assert_eq!(
        machine.apply(Command::Get { key: b"x".to_vec() }),
        Ok(Response::Value(Some(value)))
    );
}

#[test]
fn value_of_1_mib_plus_one_byte_is_rejected_and_changes_nothing() {
    let mut machine = machine_with_x();
    let put = Command::Put {
        key: b"x".to_vec(),
        value: vec![b'v'; 1024 * 1024 + 1],
    };
    assert_eq!(
        machine.apply(put),
        Err(Error::ValueTooLarge {
            len: 1024 * 1024 + 1
        })
    );
    assert_unchanged(&machine);
}

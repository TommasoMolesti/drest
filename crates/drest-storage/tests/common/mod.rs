//! Shared pieces of the milestone 2 oracles.

#![allow(dead_code)]

use std::collections::BTreeMap;

use drest_storage::{LsmStorage, MemDisk, Options, Storage};
use proptest::prelude::*;

/// A small key space, so that sequences overwrite and delete the same keys.
pub const KEYS: &[&[u8]] = &[b"a", b"b", b"c", b"ab", b"", &[0, 255]];

pub type Model = BTreeMap<Vec<u8>, Vec<u8>>;

/// A memtable of a few hundred bytes, so that flushes to SSTables happen
/// every few writes.
pub fn options() -> Options {
    Options {
        memtable_limit: 256,
    }
}

#[derive(Debug, Clone)]
pub enum Op {
    Put(usize, Vec<u8>),
    Get(usize),
    Delete(usize),
}

pub fn value() -> impl Strategy<Value = Vec<u8>> {
    prop_oneof![
        20 => prop::collection::vec(any::<u8>(), 0..16),
        1 => prop::collection::vec(any::<u8>(), 200..2000),
    ]
}

pub fn op() -> impl Strategy<Value = Op> {
    let key = 0..KEYS.len();
    prop_oneof![
        3 => (key.clone(), value()).prop_map(|(key, value)| Op::Put(key, value)),
        2 => key.clone().prop_map(Op::Get),
        2 => key.prop_map(Op::Delete),
    ]
}

/// A deterministic generator for crash choices, seeded by the test case.
pub fn keep_unsynced(seed: u64) -> impl FnMut(usize) -> usize {
    let mut state = seed;
    move |unsynced| {
        // SplitMix64.
        state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        (z % (unsynced as u64 + 1)) as usize
    }
}

/// Checks that the storage holds exactly the model, key by key.
pub fn assert_matches(storage: &mut LsmStorage<MemDisk>, model: &Model) {
    for key in KEYS {
        assert_eq!(
            storage.get(key).unwrap(),
            model.get(*key).cloned(),
            "key {key:?}"
        );
    }
}

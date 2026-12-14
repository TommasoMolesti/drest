//! Oracle 2 of milestone 2: after a crash at any point, every write that
//! returned is still there. Only the one write in progress at the crash may
//! be present or absent.
//!
//! These tests are owned by the maintainer (ADR 2); do not weaken them.

mod common;

use common::{KEYS, Model, Op, assert_matches, keep_unsynced, op};
use drest_storage::{LsmStorage, MemDisk, Storage};
use proptest::prelude::*;

#[derive(Debug, Clone)]
enum Step {
    Op(Op),
    /// Power fails between two operations.
    Crash {
        seed: u64,
    },
    /// The disk fails after `ops` more changes, inside a later operation;
    /// the machine then crashes.
    FailAfter {
        ops: u64,
        seed: u64,
    },
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        20 => op().prop_map(Step::Op),
        1 => any::<u64>().prop_map(|seed| Step::Crash { seed }),
        2 => (0..4u64, any::<u64>()).prop_map(|(ops, seed)| Step::FailAfter { ops, seed }),
    ]
}

/// Crashes the disk, reopens, and checks the contents against the model.
/// `pending` is the write in progress: its key may hold either its old or
/// its new value. The model is then updated to what survived.
fn crash_and_check(
    storage: LsmStorage<MemDisk>,
    model: &mut Model,
    pending: Option<(usize, Option<Vec<u8>>)>,
    seed: u64,
) -> LsmStorage<MemDisk> {
    let mut disk = storage.into_disk();
    disk.crash(keep_unsynced(seed));
    let mut storage = LsmStorage::open(disk).expect("open after a crash");

    if let Some((key, new)) = pending {
        let key = KEYS[key];
        let actual = storage.get(key).unwrap();
        let old = model.get(key).cloned();
        assert!(
            actual == old || actual == new,
            "key {key:?} after a crash: {actual:?} is neither the old value {old:?} nor the new {new:?}"
        );
        match actual {
            Some(value) => model.insert(key.to_vec(), value),
            None => model.remove(key),
        };
    }
    assert_matches(&mut storage, model);
    storage
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2_000))]

    #[test]
    fn acknowledged_writes_survive_crashes(steps in prop::collection::vec(step(), 0..=300)) {
        let mut storage = LsmStorage::open(MemDisk::new()).unwrap();
        let mut model = Model::new();
        let mut fail_seed = 0;

        for step in steps {
            match step {
                Step::Op(Op::Put(key, value)) => {
                    match storage.put(KEYS[key].to_vec(), value.clone()) {
                        Ok(()) => {
                            model.insert(KEYS[key].to_vec(), value);
                        }
                        Err(_) => {
                            storage = crash_and_check(storage, &mut model, Some((key, Some(value))), fail_seed);
                        }
                    }
                }
                Step::Op(Op::Delete(key)) => {
                    match storage.delete(KEYS[key]) {
                        Ok(existed) => {
                            prop_assert_eq!(existed, model.remove(KEYS[key]).is_some());
                        }
                        Err(_) => {
                            storage = crash_and_check(storage, &mut model, Some((key, None)), fail_seed);
                        }
                    }
                }
                Step::Op(Op::Get(key)) => {
                    match storage.get(KEYS[key]) {
                        Ok(value) => prop_assert_eq!(value, model.get(KEYS[key]).cloned()),
                        Err(_) => storage = crash_and_check(storage, &mut model, None, fail_seed),
                    }
                }
                Step::Crash { seed } => {
                    storage = crash_and_check(storage, &mut model, None, seed);
                }
                Step::FailAfter { ops, seed } => {
                    storage.disk_mut().fail_after(Some(ops));
                    fail_seed = seed;
                }
            }
        }

        let disk_failed = storage.disk_mut().has_failed();
        prop_assert!(!disk_failed, "every failure is followed by a crash");
        storage = crash_and_check(storage, &mut model, None, 0);
        drop(storage);
    }
}

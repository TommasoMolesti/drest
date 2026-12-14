//! Oracle 2 of milestone 2: after a crash at any point, every write that
//! returned is still there. Only the one write in progress at the crash may
//! be present or absent.
//!
//! Two kinds of crash: a power failure loses what was not synced; a process
//! death keeps everything in the operating system's cache, and a power
//! failure may follow later. Failures are injected inside writes, inside
//! flushes to SSTables (the memtable is a few hundred bytes) and inside
//! opens, including the very first open.
//!
//! These tests are owned by the maintainer (ADR 2); do not weaken them.

mod common;

use common::{KEYS, Model, Op, assert_matches, keep_unsynced, op, options};
use drest_storage::{LsmStorage, MemDisk, Storage};
use proptest::prelude::*;

#[derive(Debug, Clone, Copy)]
enum CrashKind {
    /// The machine loses power: unsynced data may be lost, and the seed
    /// decides how much of it survives.
    Power { seed: u64 },
    /// Only the process dies: nothing written is lost.
    Process,
}

/// How a restart goes: the crash, and whether the next open itself fails
/// after some changes to the disk (the process then dies again).
#[derive(Debug, Clone, Copy)]
struct Restart {
    kind: CrashKind,
    open_fails_after: Option<u64>,
}

#[derive(Debug, Clone)]
enum Step {
    Op(Op),
    /// A crash between two operations.
    Crash(Restart),
    /// The disk fails after `ops` more changes, inside a later operation,
    /// and then the restart happens.
    FailAfter {
        ops: u64,
        restart: Restart,
    },
}

fn restart() -> impl Strategy<Value = Restart> {
    let kind = prop_oneof![
        3 => any::<u64>().prop_map(|seed| CrashKind::Power { seed }),
        1 => Just(CrashKind::Process),
    ];
    (kind, prop::option::weighted(0.3, 0..16u64)).prop_map(|(kind, open_fails_after)| Restart {
        kind,
        open_fails_after,
    })
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        20 => op().prop_map(Step::Op),
        2 => restart().prop_map(Step::Crash),
        2 => (0..16u64, restart()).prop_map(|(ops, restart)| Step::FailAfter { ops, restart }),
    ]
}

/// Opens the disk. If `fails_after` is set, a first attempt fails after
/// that many changes, the process dies, and a second attempt follows.
fn open(mut disk: MemDisk, fails_after: Option<u64>) -> LsmStorage<MemDisk> {
    if let Some(ops) = fails_after {
        disk.fail_after(Some(ops));
        let opened = LsmStorage::open_with(&mut disk, options()).is_ok();
        if opened {
            disk.fail_after(None);
        } else {
            disk.restart_process();
        }
    }
    LsmStorage::open_with(disk, options()).expect("open after a crash")
}

/// Crashes, reopens, and checks the contents against the model.
/// `pending` is the write in progress: its key may hold either its old or
/// its new value. The model is then updated to what survived.
fn crash_and_check(
    storage: LsmStorage<MemDisk>,
    model: &mut Model,
    pending: Option<(usize, Option<Vec<u8>>)>,
    restart: Restart,
) -> LsmStorage<MemDisk> {
    let mut disk = storage.into_disk();
    match restart.kind {
        CrashKind::Power { seed } => disk.crash(keep_unsynced(seed)),
        CrashKind::Process => disk.restart_process(),
    }
    let mut storage = open(disk, restart.open_fails_after);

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
    fn acknowledged_writes_survive_crashes(
        first_open_fails_after in prop::option::weighted(0.3, 0..16u64),
        steps in prop::collection::vec(step(), 0..=300),
    ) {
        let mut storage = open(MemDisk::new(), first_open_fails_after);
        let mut model = Model::new();
        let mut on_failure = Restart { kind: CrashKind::Process, open_fails_after: None };

        for step in steps {
            match step {
                Step::Op(Op::Put(key, value)) => {
                    match storage.put(KEYS[key].to_vec(), value.clone()) {
                        Ok(()) => {
                            model.insert(KEYS[key].to_vec(), value);
                        }
                        Err(_) => {
                            storage = crash_and_check(storage, &mut model, Some((key, Some(value))), on_failure);
                        }
                    }
                }
                Step::Op(Op::Delete(key)) => {
                    match storage.delete(KEYS[key]) {
                        Ok(existed) => {
                            prop_assert_eq!(existed, model.remove(KEYS[key]).is_some());
                        }
                        Err(_) => {
                            storage = crash_and_check(storage, &mut model, Some((key, None)), on_failure);
                        }
                    }
                }
                Step::Op(Op::Get(key)) => {
                    match storage.get(KEYS[key]) {
                        Ok(value) => prop_assert_eq!(value, model.get(KEYS[key]).cloned()),
                        Err(_) => storage = crash_and_check(storage, &mut model, None, on_failure),
                    }
                }
                Step::Crash(restart) => {
                    storage = crash_and_check(storage, &mut model, None, restart);
                }
                Step::FailAfter { ops, restart } => {
                    storage.disk_mut().fail_after(Some(ops));
                    on_failure = restart;
                }
            }
        }

        let disk_failed = storage.disk_mut().has_failed();
        prop_assert!(!disk_failed, "every failure is followed by a crash");
        let power_failure = Restart { kind: CrashKind::Power { seed: 0 }, open_fails_after: None };
        storage = crash_and_check(storage, &mut model, None, power_failure);
        drop(storage);
    }
}

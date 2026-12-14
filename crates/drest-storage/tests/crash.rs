//! Oracle 2 of milestone 2: after a crash at any point, every write that
//! returned is still there. Only the one write in progress at the crash may
//! be present or absent.
//!
//! Two kinds of crash: a power failure loses what was not synced; a process
//! death keeps everything in the operating system's cache, and a power
//! failure may follow later. Failures are injected inside writes, inside
//! flushes to SSTables and compactions (the memtable is a few hundred
//! bytes, so both happen every few writes) and inside opens, including the
//! very first open. A second test crashes at every single disk operation of
//! one write that triggers both a flush and a compaction.
//!
//! These tests are owned by the maintainer (ADR 2); do not weaken them.

mod common;

use common::{KEYS, Model, Op, assert_matches, keep_unsynced, op, options};
use drest_storage::{Disk, LsmStorage, MemDisk, Storage};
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
    (kind, prop::option::weighted(0.3, 0..32u64)).prop_map(|(kind, open_fails_after)| Restart {
        kind,
        open_fails_after,
    })
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        20 => op().prop_map(Step::Op),
        2 => restart().prop_map(Step::Crash),
        2 => (0..32u64, restart()).prop_map(|(ops, restart)| Step::FailAfter { ops, restart }),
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
        first_open_fails_after in prop::option::weighted(0.3, 0..32u64),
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

/// Every point where a crash can hit a write that triggers a flush and a
/// compaction, with each kind of crash: power failure keeping none or all of
/// the unsynced bytes, and process death.
#[test]
fn a_crash_at_every_step_of_a_compaction_keeps_acknowledged_writes() {
    // Three tables, and a memtable one write away from a flush. Some keys
    // are deleted along the way, so the tables hold tombstones that hide
    // values in older tables, and the compaction must drop both.
    let mut base = MemDisk::new();
    let mut model = Model::new();
    let mut storage = LsmStorage::open_with(&mut base, options()).unwrap();
    let mut deleted = 0;
    let mut i = 0u8;
    loop {
        let key = KEYS[usize::from(i) % KEYS.len()];
        let value = vec![i; 40];
        if i % 4 == 2 && model.contains_key(key) {
            assert!(storage.delete(key).unwrap());
            model.remove(key);
            deleted += 1;
            i = i.wrapping_add(1);
            continue;
        }
        let tables_before = storage.table_count();
        let mut probe = storage.disk_mut().clone();
        // Stop before the write that would make the fourth table.
        if tables_before == 3 {
            let mut copy = LsmStorage::open_with(&mut probe, options()).unwrap();
            copy.put(key.to_vec(), value.clone()).unwrap();
            if copy.compaction_count() > 0 {
                break;
            }
        }
        storage.put(key.to_vec(), value.clone()).unwrap();
        model.insert(key.to_vec(), value);
        i = i.wrapping_add(1);
    }
    assert!(deleted >= 3, "only {deleted} deletes before the compaction");
    assert!(
        model.len() < KEYS.len(),
        "some key must be deleted when the compaction runs"
    );
    drop(storage);

    let key = KEYS[usize::from(i) % KEYS.len()];
    let new = vec![i; 40];
    let mut steps = 0;
    for ops in 0.. {
        let mut finished = false;
        for kind in 0..3 {
            let mut disk = base.clone();
            let mut storage = LsmStorage::open_with(&mut disk, options()).unwrap();
            storage.disk_mut().fail_after(Some(ops));
            let result = storage.put(key.to_vec(), new.clone());
            finished = result.is_ok();
            if finished {
                assert_eq!(storage.compaction_count(), 1);
            }
            drop(storage);
            match kind {
                0 => disk.crash(|_| 0),
                1 => disk.crash(|unsynced| unsynced),
                _ => disk.restart_process(),
            }
            let mut storage =
                LsmStorage::open_with(&mut disk, options()).expect("open after a crash");
            for check in KEYS {
                let actual = storage.get(check).unwrap();
                if *check == key {
                    let old = model.get(key).cloned();
                    assert!(
                        actual == old || actual == Some(new.clone()),
                        "crash after {ops} operations, kind {kind}: {actual:?}"
                    );
                    if finished {
                        assert_eq!(actual, Some(new.clone()), "an acknowledged write was lost");
                    }
                } else {
                    assert_eq!(
                        actual,
                        model.get(*check).cloned(),
                        "key {check:?}, crash after {ops} operations, kind {kind}"
                    );
                }
            }
            let files = storage.disk_mut().list().unwrap();
            let tables = files.iter().filter(|name| name.ends_with(".sst")).count();
            assert_eq!(
                tables,
                storage.table_count(),
                "no orphan tables after open: {files:?}"
            );
        }
        steps = ops;
        if finished {
            break;
        }
    }
    assert!(
        steps > 15,
        "the write went through only {steps} disk operations"
    );
}

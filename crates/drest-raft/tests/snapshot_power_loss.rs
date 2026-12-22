//! Oracle 5 of milestone 5a: snapshots survive power loss.
//!
//! Power is cut at every disk operation of taking a snapshot, of installing
//! one that replaces the log, and of the recovery that finishes a snapshot
//! cut short. Reopening always gives the state before or the state after,
//! and never loses a committed entry.
//!
//! These tests are owned by the maintainer (ADR 2); do not weaken them.

use drest_core::{Command, Configuration, Response, Session};
use drest_raft::log::{DurableState, Entry, SavedResult, Snapshot};
use drest_storage::MemDisk;

fn entry(term: u64, seq: u64) -> Entry {
    Entry::operation(
        term,
        Session { client: 1, seq },
        Command::Put {
            key: b"k".to_vec(),
            value: seq.to_string().into_bytes(),
        },
    )
}

fn snapshot(index: u64, term: u64) -> Snapshot {
    Snapshot {
        index,
        term,
        data: vec![(b"k".to_vec(), index.to_string().into_bytes())],
        sessions: vec![(1, index, SavedResult::Ok(Response::Ok))],
        configuration: Configuration::of_voters([1, 2, 3]),
    }
}

/// What a reopened state holds, to compare with the expected ones.
#[derive(Debug, PartialEq)]
struct Seen {
    term: u64,
    voted_for: Option<u64>,
    snapshot: Option<Snapshot>,
    first: u64,
    entries: Vec<Entry>,
}

fn seen(disk: &mut MemDisk) -> Seen {
    let state = DurableState::open(disk).expect("the state reopens");
    let first = state.snapshot_index() + 1;
    Seen {
        term: state.term(),
        voted_for: state.voted_for(),
        snapshot: state.snapshot().cloned(),
        first,
        entries: state.entries_from(first, usize::MAX),
    }
}

/// A disk holding term 3, a vote for node 2 and entries 1 to 150, all of
/// term 1 to 3.
fn base_disk() -> MemDisk {
    let mut disk = MemDisk::new();
    let mut state = DurableState::open(&mut disk).unwrap();
    state.set_vote(3, Some(2)).unwrap();
    let entries: Vec<Entry> = (1..=150).map(|i| entry(1 + i / 60, i)).collect();
    state.replace_from(None, &entries).unwrap();
    drop(state);
    disk
}

/// Runs `change` on a state opened on a copy of `base`, with the disk set
/// to fail after `ops` operations; returns the disk and whether the change
/// finished.
fn cut_after(
    base: &MemDisk,
    ops: u64,
    change: &dyn Fn(&mut DurableState<&mut MemDisk>) -> bool,
) -> (MemDisk, bool) {
    let mut disk = base.clone();
    // Opening may change the disk too, when it finishes a snapshot cut
    // short, so it may fail as well.
    disk.fail_after(Some(ops));
    let mut state = match DurableState::open(&mut disk) {
        Ok(state) => state,
        Err(_) => return (disk, false),
    };
    let done = change(&mut state);
    drop(state);
    (disk, done)
}

/// Checks every power cut during `change` on `base`: after it, reopening
/// gives `before` or `after`, keeping between none and all of the
/// unsynced bytes. Returns how many cuts were tried.
fn every_cut(
    base: &MemDisk,
    change: &dyn Fn(&mut DurableState<&mut MemDisk>) -> bool,
    before: &Seen,
    after: &Seen,
) -> u64 {
    for ops in 0.. {
        for keep_all in [false, true] {
            let (mut disk, done) = cut_after(base, ops, change);
            disk.crash(|unsynced| if keep_all { unsynced } else { 0 });
            let now = seen(&mut disk);
            assert!(
                now == *before || now == *after,
                "cut after {ops} operations (keep unsynced: {keep_all}): {now:?}"
            );
            if done {
                assert_eq!(now, *after, "the change finished but did not last");
                if keep_all {
                    return ops;
                }
            }
        }
    }
    unreachable!()
}

#[test]
fn taking_a_snapshot_survives_a_power_cut_at_every_step() {
    let base = base_disk();
    let mut copy = base.clone();
    let before = seen(&mut copy);
    let take = |state: &mut DurableState<&mut MemDisk>| {
        let term = state.term_at(100).unwrap();
        state.save_snapshot(snapshot(100, term)).is_ok()
    };
    let mut done = base.clone();
    let mut state = DurableState::open(&mut done).unwrap();
    assert!(take(&mut state));
    drop(state);
    let after = seen(&mut done);
    assert_eq!(after.first, 101);
    assert_eq!(after.entries, before.entries[100..]);
    let cuts = every_cut(&base, &take, &before, &after);
    assert!(cuts >= 10, "only {cuts} operations");
}

#[test]
fn installing_a_snapshot_that_replaces_the_log_survives_a_power_cut_at_every_step() {
    let base = base_disk();
    let mut copy = base.clone();
    let before = seen(&mut copy);
    // The leader's snapshot ends at 200, past this node's log.
    let install =
        |state: &mut DurableState<&mut MemDisk>| state.save_snapshot(snapshot(200, 4)).is_ok();
    let mut done = base.clone();
    let mut state = DurableState::open(&mut done).unwrap();
    assert!(install(&mut state));
    drop(state);
    let after = seen(&mut done);
    assert_eq!((after.first, after.entries.len()), (201, 0));
    assert_eq!((after.term, after.voted_for), (3, Some(2)));
    every_cut(&base, &install, &before, &after);
}

#[test]
fn recovery_of_a_snapshot_cut_short_survives_a_power_cut_at_every_step() {
    let base = base_disk();
    // Cut power after the snapshot file was renamed into place, before the
    // log was rewritten.
    let mut half = None;
    for ops in 0.. {
        let (mut disk, done) = cut_after(&base, ops, &|state| {
            let term = state.term_at(100).unwrap();
            state.save_snapshot(snapshot(100, term)).is_ok()
        });
        assert!(!done, "never found the half-done state");
        disk.crash(|_| 0);
        let names = drest_storage::Disk::list(&mut disk).unwrap();
        let log_len = disk.file_len(drest_raft::log::FILE).unwrap();
        if names.iter().any(|n| n == drest_raft::log::SNAPSHOT_FILE)
            && log_len == base.file_len(drest_raft::log::FILE).unwrap()
        {
            half = Some(disk);
            break;
        }
    }
    let half = half.unwrap();
    let mut copy = base.clone();
    let mut state = DurableState::open(&mut copy).unwrap();
    let term = state.term_at(100).unwrap();
    state.save_snapshot(snapshot(100, term)).unwrap();
    drop(state);
    let after = seen(&mut copy);
    // Opening the half-done state finishes the job, and a cut while it does
    // leaves the half-done state, which still opens to the same thing.
    every_cut(&half, &|_| true, &after, &after);
}

#[test]
fn committed_entries_stay_readable_after_snapshots_and_restarts() {
    let mut disk = base_disk();
    for (index, round) in [(100, 0), (150, 1)] {
        let mut state = DurableState::open(&mut disk).unwrap();
        let term = state.term_at(index).unwrap();
        state.save_snapshot(snapshot(index, term)).unwrap();
        if round == 0 {
            state.replace_from(None, &[entry(3, 151)]).unwrap();
        }
        drop(state);
        disk.crash(|_| 0);
    }
    let now = seen(&mut disk);
    assert_eq!(now.snapshot.unwrap().index, 150);
    assert_eq!(now.entries, [entry(3, 151)]);
    assert_eq!((now.term, now.voted_for), (3, Some(2)));
}

#[test]
fn a_node_keeps_working_after_finishing_an_install_cut_short() {
    let base = base_disk();
    // Cut power after the leader's snapshot, which replaces the whole log,
    // was renamed into place but before the log was rewritten.
    let install =
        |state: &mut DurableState<&mut MemDisk>| state.save_snapshot(snapshot(200, 4)).is_ok();
    let base_log = base.file_len(drest_raft::log::FILE).unwrap();
    let mut half = None;
    for ops in 0.. {
        let (mut disk, done) = cut_after(&base, ops, &install);
        assert!(!done, "never found the half-done state");
        disk.crash(|_| 0);
        let names = drest_storage::Disk::list(&mut disk).unwrap();
        if names.iter().any(|n| n == drest_raft::log::SNAPSHOT_FILE)
            && disk.file_len(drest_raft::log::FILE) == Some(base_log)
        {
            half = Some(disk);
            break;
        }
    }
    let mut disk = half.unwrap();
    // The node goes on: new entries, then a conflict removes some.
    let mut state = DurableState::open(&mut disk).unwrap();
    assert_eq!((state.snapshot_index(), state.last_index()), (200, 200));
    state
        .replace_from(None, &[entry(4, 201), entry(4, 202), entry(4, 203)])
        .unwrap();
    state.replace_from(Some(202), &[entry(5, 204)]).unwrap();
    drop(state);
    disk.crash(|_| 0);
    let now = seen(&mut disk);
    assert_eq!(now.first, 201);
    assert_eq!(now.entries, [entry(4, 201), entry(5, 204)]);
}

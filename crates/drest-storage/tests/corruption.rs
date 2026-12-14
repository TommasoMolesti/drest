//! Oracle 3 of milestone 2: damaged data is detected; it never comes back
//! changed without an error.
//!
//! These tests are owned by the maintainer (ADR 2); do not weaken them.

use std::io::ErrorKind;

use drest_storage::{Disk, LsmStorage, MemDisk, Storage};

const LOG: &str = "000001.log";

/// A disk with ten acknowledged puts, and the log length after each one.
fn disk_with_ten_puts() -> (MemDisk, Vec<usize>) {
    let mut storage = LsmStorage::open(MemDisk::new()).unwrap();
    let mut ends = Vec::new();
    for i in 0..10u8 {
        storage
            .put(vec![b'k', i], vec![i; usize::from(i) * 3])
            .unwrap();
        ends.push(storage.disk_mut().file_len(LOG).unwrap());
    }
    (storage.into_disk(), ends)
}

fn contents(storage: &mut LsmStorage<MemDisk>) -> Vec<Option<Vec<u8>>> {
    (0..10u8)
        .map(|i| storage.get(&[b'k', i]).unwrap())
        .collect()
}

fn expected(puts: usize) -> Vec<Option<Vec<u8>>> {
    (0..10u8)
        .map(|i| (usize::from(i) < puts).then(|| vec![i; usize::from(i) * 3]))
        .collect()
}

#[test]
fn damage_before_the_last_record_fails_to_open() {
    let (disk, ends) = disk_with_ten_puts();
    let last_start = ends[8];
    for offset in 0..last_start {
        let mut damaged = disk.clone();
        damaged.corrupt_byte(LOG, offset);
        let error = LsmStorage::open(damaged).expect_err("damage must be detected");
        assert_eq!(error.kind(), ErrorKind::InvalidData, "byte {offset}");
    }
}

#[test]
fn damage_in_the_last_record_never_returns_changed_data() {
    let (disk, ends) = disk_with_ten_puts();
    for offset in ends[8]..ends[9] {
        let mut damaged = disk.clone();
        damaged.corrupt_byte(LOG, offset);
        if let Ok(mut storage) = LsmStorage::open(damaged) {
            assert_eq!(contents(&mut storage), expected(9), "byte {offset}");
        }
    }
}

#[test]
fn every_torn_tail_keeps_the_complete_records() {
    let (disk, ends) = disk_with_ten_puts();
    for len in 0..=ends[9] {
        let mut torn = disk.clone();
        torn.truncate(LOG, len as u64).unwrap();
        let mut storage = LsmStorage::open(torn).expect("a torn tail is not corruption");
        let complete = ends.iter().filter(|&&end| end <= len).count();
        assert_eq!(contents(&mut storage), expected(complete), "length {len}");
    }
}

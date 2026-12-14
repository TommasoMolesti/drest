//! Oracle 3 of milestone 2: damaged data is detected; it never comes back
//! changed without an error. Damage in the middle of the log, in an
//! SSTable or in the manifest makes the database refuse to open.
//!
//! These tests are owned by the maintainer (ADR 2); do not weaken them.

use std::io::ErrorKind;

use drest_storage::{Disk, LsmStorage, MemDisk, Options, Storage};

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

type Entries = Vec<(Vec<u8>, Vec<u8>)>;

/// A disk whose data is in two or more SSTables plus the log.
fn disk_with_tables() -> (MemDisk, Entries) {
    let options = Options {
        memtable_limit: 200,
    };
    let mut storage = LsmStorage::open_with(MemDisk::new(), options.clone()).unwrap();
    let mut entries = Vec::new();
    for i in 0..40u8 {
        let entry = (vec![b't', i], vec![i; 12]);
        storage.put(entry.0.clone(), entry.1.clone()).unwrap();
        entries.push(entry);
    }
    assert!(storage.table_count() >= 2);
    (storage.into_disk(), entries)
}

#[test]
fn every_flipped_byte_of_an_sstable_or_the_manifest_fails_to_open() {
    let (mut disk, entries) = disk_with_tables();
    let files: Vec<String> = disk
        .list()
        .unwrap()
        .into_iter()
        .filter(|name| name.ends_with(".sst") || name == "MANIFEST")
        .collect();
    assert!(files.len() >= 3, "{files:?}");
    for name in &files {
        for offset in 0..disk.file_len(name).unwrap() {
            let mut damaged = disk.clone();
            damaged.corrupt_byte(name, offset);
            let error = LsmStorage::open(damaged).expect_err("damage must be detected");
            assert_eq!(error.kind(), ErrorKind::InvalidData, "{name} byte {offset}");
        }
    }
    // The undamaged disk still opens with every value.
    let mut storage = LsmStorage::open(disk).unwrap();
    for (key, value) in entries {
        assert_eq!(storage.get(&key).unwrap(), Some(value));
    }
}

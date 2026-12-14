//! The LSM-tree storage engine.
//!
//! Every change is first appended to the write-ahead log and synced, then
//! applied to the memtable, an ordered map in memory. On open, the log is
//! replayed to rebuild the memtable. Later parts of milestone 2 flush the
//! memtable to SSTables and compact them.

use std::collections::BTreeMap;
use std::io;

use crate::wal::{self, Record};
use crate::{Disk, Storage, StorageError};

const LOG_SUFFIX: &str = ".log";

fn log_name(number: u64) -> String {
    format!("{number:06}{LOG_SUFFIX}")
}

fn log_number(name: &str) -> Option<u64> {
    let digits = name.strip_suffix(LOG_SUFFIX)?;
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

/// A storage engine that keeps its data on a [`Disk`] as an LSM-tree.
///
/// A write that returns `Ok` has been synced to the disk and survives a
/// crash. After any failed write the engine refuses further writes, since
/// it no longer knows what reached the disk: reopen it to recover.
#[derive(Debug)]
pub struct LsmStorage<D> {
    disk: D,
    /// Recent changes; `None` is a tombstone, a delete that hides older
    /// values of the key.
    memtable: BTreeMap<Vec<u8>, Option<Vec<u8>>>,
    log: String,
    failed: bool,
}

impl<D: Disk> LsmStorage<D> {
    /// Opens the database on `disk`, creating it if the disk is empty, and
    /// recovers every write that was acknowledged before a crash.
    ///
    /// Fails if the data on disk is damaged.
    pub fn open(mut disk: D) -> Result<Self, StorageError> {
        let mut logs: Vec<(u64, String)> = disk
            .list()?
            .into_iter()
            .filter_map(|name| log_number(&name).map(|number| (number, name)))
            .collect();
        logs.sort();

        let mut memtable = BTreeMap::new();
        for (index, (_, name)) in logs.iter().enumerate() {
            let data = disk.read(name)?;
            let replay = wal::replay(&data)?;
            if replay.valid_len < data.len() {
                if index + 1 < logs.len() {
                    return Err(StorageError::corruption(format!(
                        "log {name} ends with an incomplete record but is not the newest log"
                    )));
                }
                disk.truncate(name, replay.valid_len as u64)?;
            }
            // Always: what was just read may exist only in the operating
            // system's cache, left by a process that died before syncing.
            // It is about to become visible to readers, so it must survive
            // a power failure from now on.
            disk.sync(name)?;
            for record in replay.records {
                match record {
                    Record::Put { key, value } => memtable.insert(key, Some(value)),
                    Record::Delete { key } => memtable.insert(key, None),
                };
            }
        }

        let log = match logs.pop() {
            Some((_, name)) => name,
            None => {
                let name = log_name(1);
                disk.create(&name)?;
                disk.sync(&name)?;
                name
            }
        };
        // Always, not only after creating the log: an earlier process may
        // have created it and died before syncing the directory, and then
        // the log's name, and every write in it, would not be durable.
        disk.sync_dir()?;

        Ok(Self {
            disk,
            memtable,
            log,
            failed: false,
        })
    }

    /// The disk, for tests and the simulator.
    pub fn disk_mut(&mut self) -> &mut D {
        &mut self.disk
    }

    /// Closes the engine and returns its disk.
    pub fn into_disk(self) -> D {
        self.disk
    }

    /// Appends a record to the log and syncs it.
    fn log_write(&mut self, record: &[u8]) -> Result<(), StorageError> {
        if self.failed {
            return Err(StorageError::new(
                io::ErrorKind::Other,
                "an earlier write failed; reopen the database",
            ));
        }
        let result = self
            .disk
            .append(&self.log, record)
            .and_then(|()| self.disk.sync(&self.log));
        if result.is_err() {
            self.failed = true;
        }
        result
    }
}

impl<D: Disk> Storage for LsmStorage<D> {
    fn get(&mut self, key: &[u8]) -> Result<Option<Vec<u8>>, StorageError> {
        Ok(self.memtable.get(key).cloned().flatten())
    }

    fn put(&mut self, key: Vec<u8>, value: Vec<u8>) -> Result<(), StorageError> {
        self.log_write(&wal::encode_put(&key, &value))?;
        self.memtable.insert(key, Some(value));
        Ok(())
    }

    fn delete(&mut self, key: &[u8]) -> Result<bool, StorageError> {
        if !matches!(self.memtable.get(key), Some(Some(_))) {
            return Ok(false);
        }
        self.log_write(&wal::encode_delete(key))?;
        self.memtable.insert(key.to_vec(), None);
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MemDisk;

    fn reopen(storage: LsmStorage<MemDisk>) -> LsmStorage<MemDisk> {
        LsmStorage::open(storage.into_disk()).unwrap()
    }

    #[test]
    fn data_survives_a_reopen() {
        let mut storage = LsmStorage::open(MemDisk::new()).unwrap();
        storage.put(b"x".to_vec(), b"1".to_vec()).unwrap();
        storage.put(b"y".to_vec(), b"2".to_vec()).unwrap();
        assert!(storage.delete(b"y").unwrap());
        let mut storage = reopen(storage);
        assert_eq!(storage.get(b"x").unwrap(), Some(b"1".to_vec()));
        assert_eq!(storage.get(b"y").unwrap(), None);
        assert!(!storage.delete(b"y").unwrap());
    }

    #[test]
    fn acknowledged_writes_survive_a_crash() {
        let mut storage = LsmStorage::open(MemDisk::new()).unwrap();
        storage.put(b"x".to_vec(), b"1".to_vec()).unwrap();
        let mut disk = storage.into_disk();
        disk.crash(|_| 0);
        let mut storage = LsmStorage::open(disk).unwrap();
        assert_eq!(storage.get(b"x").unwrap(), Some(b"1".to_vec()));
    }

    #[test]
    fn refuses_writes_after_a_failed_write() {
        let mut storage = LsmStorage::open(MemDisk::new()).unwrap();
        storage.disk_mut().fail_after(Some(0));
        assert!(storage.put(b"x".to_vec(), b"1".to_vec()).is_err());
        let mut disk = storage.into_disk();
        disk.crash(|_| 0);
        let mut storage = LsmStorage::open(disk).unwrap();
        storage.disk_mut().fail_after(Some(1));
        assert!(storage.put(b"x".to_vec(), b"1".to_vec()).is_err());
        storage.disk_mut().crash(|unsynced| unsynced);
        let error = storage.put(b"y".to_vec(), b"2".to_vec()).unwrap_err();
        assert!(error.to_string().contains("reopen"));
    }

    #[test]
    fn an_interrupted_write_is_cut_off_on_open() {
        let mut storage = LsmStorage::open(MemDisk::new()).unwrap();
        storage.put(b"x".to_vec(), b"1".to_vec()).unwrap();
        let synced = storage.disk_mut().file_len("000001.log").unwrap();
        storage.disk_mut().fail_after(Some(1));
        assert!(storage.put(b"y".to_vec(), b"2".to_vec()).is_err());
        let mut disk = storage.into_disk();
        disk.crash(|_| 3);
        let mut storage = LsmStorage::open(disk).unwrap();
        assert_eq!(storage.disk_mut().file_len("000001.log"), Some(synced));
        assert_eq!(storage.get(b"y").unwrap(), None);
        storage.put(b"z".to_vec(), b"3".to_vec()).unwrap();
        let mut storage = reopen(storage);
        assert_eq!(storage.get(b"z").unwrap(), Some(b"3".to_vec()));
    }

    #[test]
    fn a_log_left_by_an_interrupted_open_becomes_durable() {
        // Every point where the first open can die, followed by a restart
        // of the process and then a power failure.
        for ops in 0..4 {
            let mut disk = MemDisk::new();
            disk.fail_after(Some(ops));
            let _ = LsmStorage::open(&mut disk);
            disk.restart_process();
            let mut storage = LsmStorage::open(&mut disk).unwrap();
            storage.put(b"x".to_vec(), b"1".to_vec()).unwrap();
            disk.crash(|_| 0);
            let mut storage = LsmStorage::open(&mut disk).unwrap();
            assert_eq!(
                storage.get(b"x").unwrap(),
                Some(b"1".to_vec()),
                "failure after {ops} changes"
            );
        }
    }

    #[test]
    fn parses_log_names() {
        assert_eq!(log_name(1), "000001.log");
        assert_eq!(log_number("000042.log"), Some(42));
        assert_eq!(log_number(".log"), None);
        assert_eq!(log_number("x1.log"), None);
        assert_eq!(log_number("000001.sst"), None);
    }
}

//! The LSM-tree storage engine.
//!
//! Every change is first appended to the write-ahead log and synced, then
//! applied to the memtable, an ordered map in memory. When the memtable is
//! full it is written out as an SSTable, the manifest is updated to list
//! it, and a new log is started. When there are four SSTables they are
//! compacted into one. Reads check the memtable, then the SSTables from
//! newest to oldest.
//!
//! Files on the disk: `NNNNNN.log` logs, `NNNNNN.sst` SSTables (both
//! numbered from one shared counter) and `MANIFEST`.

use std::collections::BTreeMap;
use std::io;
use std::mem;

use crate::manifest::{self, Manifest};
use crate::sstable::{self, Entry, Table};
use crate::wal::{self, Record};
use crate::{Disk, Storage, StorageError};

const LOG_SUFFIX: &str = ".log";
const TABLE_SUFFIX: &str = ".sst";

/// Number of SSTables that triggers a compaction.
const COMPACTION_TRIGGER: usize = 4;

fn log_name(number: u64) -> String {
    format!("{number:06}{LOG_SUFFIX}")
}

fn table_name(number: u64) -> String {
    format!("{number:06}{TABLE_SUFFIX}")
}

/// The number of a file named `NNNNNN<suffix>`.
fn file_number(name: &str, suffix: &str) -> Option<u64> {
    let digits = name.strip_suffix(suffix)?;
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

fn log_number(name: &str) -> Option<u64> {
    file_number(name, LOG_SUFFIX)
}

/// Settings of an [`LsmStorage`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Options {
    /// Size, in bytes of log records, at which the memtable is flushed to
    /// an SSTable. 4 MiB by default; tests use a few hundred bytes so that
    /// flushes happen often.
    pub memtable_limit: usize,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            memtable_limit: 4 * 1024 * 1024,
        }
    }
}

/// A storage engine that keeps its data on a [`Disk`] as an LSM-tree.
///
/// A write that returns `Ok` has been synced to the disk and survives a
/// crash. After any failed write the engine refuses further writes, since
/// it no longer knows what reached the disk: reopen it to recover.
#[derive(Debug)]
pub struct LsmStorage<D> {
    disk: D,
    options: Options,
    /// Recent changes; `None` is a tombstone, a delete that hides older
    /// values of the key.
    memtable: BTreeMap<Vec<u8>, Entry>,
    /// Bytes written to the current log, the measure of the memtable size.
    memtable_bytes: usize,
    /// Live SSTables with their numbers, oldest first.
    tables: Vec<(u64, Table)>,
    log: u64,
    next_file: u64,
    compactions: u64,
    failed: bool,
}

impl<D: Disk> LsmStorage<D> {
    /// Opens the database on `disk` with default options. See
    /// [`LsmStorage::open_with`].
    pub fn open(disk: D) -> Result<Self, StorageError> {
        Self::open_with(disk, Options::default())
    }

    /// Opens the database on `disk`, creating it if the disk is empty, and
    /// recovers every write that was acknowledged before a crash.
    ///
    /// Fails if the data on disk is damaged.
    pub fn open_with(mut disk: D, options: Options) -> Result<Self, StorageError> {
        let names = disk.list()?;
        let manifest = Manifest::read(&mut disk, &names)?.unwrap_or(Manifest {
            next_file: 1,
            log: 0,
            tables: Vec::new(),
        });

        let mut next_file = manifest.next_file;
        for name in &names {
            if let Some(number) = log_number(name).or_else(|| file_number(name, TABLE_SUFFIX)) {
                next_file = next_file.max(number + 1);
            }
        }

        let mut tables = Vec::new();
        for &number in &manifest.tables {
            tables.push((number, Table::open(&mut disk, &table_name(number))?));
        }

        let mut logs: Vec<(u64, &String)> = names
            .iter()
            .filter_map(|name| log_number(name).map(|number| (number, name)))
            .filter(|&(number, _)| number >= manifest.log)
            .collect();
        logs.sort();

        let mut memtable = BTreeMap::new();
        let mut memtable_bytes = 0;
        for (index, &(_, name)) in logs.iter().enumerate() {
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
            memtable_bytes += replay.valid_len;
            for record in replay.records {
                match record {
                    Record::Put { key, value } => memtable.insert(key, Some(value)),
                    Record::Delete { key } => memtable.insert(key, None),
                };
            }
        }

        let log = match logs.last() {
            Some(&(number, _)) => number,
            None => {
                let number = next_file;
                next_file += 1;
                disk.create(&log_name(number))?;
                disk.sync(&log_name(number))?;
                number
            }
        };

        // Files left behind by a flush that a crash interrupted, or by a
        // flush that finished but had not yet removed its old log.
        for name in &names {
            let orphan = match (log_number(name), file_number(name, TABLE_SUFFIX)) {
                (Some(number), _) => number < manifest.log,
                (_, Some(number)) => !manifest.tables.contains(&number),
                _ => name == manifest::TEMP,
            };
            if orphan {
                disk.delete(name)?;
            }
        }

        // Always, not only after creating the log: an earlier process may
        // have created it and died before syncing the directory, and then
        // the log's name, and every write in it, would not be durable.
        disk.sync_dir()?;

        Ok(Self {
            disk,
            options,
            memtable,
            memtable_bytes,
            tables,
            log,
            next_file,
            compactions: 0,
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

    /// Number of live SSTables.
    pub fn table_count(&self) -> usize {
        self.tables.len()
    }

    /// Number of compactions since this engine was opened.
    pub fn compaction_count(&self) -> u64 {
        self.compactions
    }

    /// Logs a change, applies it to the memtable, flushes the memtable if it
    /// is full, and compacts if there are enough SSTables. If the flush or
    /// the compaction fails the change is still durable, but the error is
    /// returned and the engine refuses further writes.
    fn write(&mut self, key: Vec<u8>, entry: Entry) -> Result<(), StorageError> {
        if self.failed {
            return Err(StorageError::new(
                io::ErrorKind::Other,
                "an earlier write failed; reopen the database",
            ));
        }
        let record = match &entry {
            Some(value) => wal::encode_put(&key, value),
            None => wal::encode_delete(&key),
        };
        let log = log_name(self.log);
        let result = self
            .disk
            .append(&log, &record)
            .and_then(|()| self.disk.sync(&log));
        if let Err(error) = result {
            self.failed = true;
            return Err(error);
        }
        self.memtable.insert(key, entry);
        self.memtable_bytes += record.len();

        if self.memtable_bytes >= self.options.memtable_limit {
            let result = self.flush().and_then(|()| {
                if self.tables.len() >= COMPACTION_TRIGGER {
                    self.compact()
                } else {
                    Ok(())
                }
            });
            if let Err(error) = result {
                self.failed = true;
                return Err(error);
            }
        }
        Ok(())
    }

    /// Merges every SSTable into one. Only the newest version of each key
    /// is kept, and tombstones are dropped, since no older table remains
    /// for them to hide anything in. Runs in the calling thread.
    ///
    /// As with a flush, the new table is synced before the manifest names
    /// it, and the old tables are deleted only after the new manifest is in
    /// place; a crash in between leaves files that open removes.
    fn compact(&mut self) -> Result<(), StorageError> {
        let mut merged = BTreeMap::new();
        for (_, table) in &self.tables {
            for (key, entry) in table.entries(&mut self.disk)? {
                merged.insert(key, entry);
            }
        }
        merged.retain(|_, entry| entry.is_some());

        let table_number = self.next_file;
        self.next_file += 1;
        let name = table_name(table_number);
        self.disk.create(&name)?;
        self.disk.append(&name, &sstable::build(&merged))?;
        self.disk.sync(&name)?;
        Manifest {
            next_file: self.next_file,
            log: self.log,
            tables: vec![table_number],
        }
        .write(&mut self.disk)?;

        let table = Table::open(&mut self.disk, &name)?;
        let old = mem::replace(&mut self.tables, vec![(table_number, table)]);
        self.compactions += 1;
        for (number, _) in old {
            self.disk.delete(&table_name(number))?;
        }
        Ok(())
    }

    /// Writes the memtable to a new SSTable and starts a new log.
    ///
    /// The order makes every crash safe: the table and the new log are
    /// synced before the manifest names them, and the old log is deleted
    /// only after the new manifest is in place. Until then, a restart reads
    /// the old manifest and replays the old log, and removes the new files.
    fn flush(&mut self) -> Result<(), StorageError> {
        let table_number = self.next_file;
        let log_number = table_number + 1;
        self.next_file += 2;

        let name = table_name(table_number);
        self.disk.create(&name)?;
        self.disk.append(&name, &sstable::build(&self.memtable))?;
        self.disk.sync(&name)?;
        self.disk.create(&log_name(log_number))?;
        self.disk.sync(&log_name(log_number))?;

        let mut tables: Vec<u64> = self.tables.iter().map(|&(number, _)| number).collect();
        tables.push(table_number);
        Manifest {
            next_file: self.next_file,
            log: log_number,
            tables,
        }
        .write(&mut self.disk)?;

        let table = Table::open(&mut self.disk, &name)?;
        self.tables.push((table_number, table));
        self.memtable.clear();
        self.memtable_bytes = 0;
        let old_log = mem::replace(&mut self.log, log_number);
        self.disk.delete(&log_name(old_log))
    }
}

impl<D: Disk> Storage for LsmStorage<D> {
    fn get(&mut self, key: &[u8]) -> Result<Option<Vec<u8>>, StorageError> {
        if let Some(entry) = self.memtable.get(key) {
            return Ok(entry.clone());
        }
        for (_, table) in self.tables.iter().rev() {
            if let Some(entry) = table.get(&mut self.disk, key)? {
                return Ok(entry);
            }
        }
        Ok(None)
    }

    fn put(&mut self, key: Vec<u8>, value: Vec<u8>) -> Result<(), StorageError> {
        self.write(key, Some(value))
    }

    fn delete(&mut self, key: &[u8]) -> Result<bool, StorageError> {
        if self.get(key)?.is_none() {
            return Ok(false);
        }
        self.write(key.to_vec(), None)?;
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
    fn parses_file_names() {
        assert_eq!(log_name(1), "000001.log");
        assert_eq!(table_name(2), "000002.sst");
        assert_eq!(log_number("000042.log"), Some(42));
        assert_eq!(log_number(".log"), None);
        assert_eq!(log_number("x1.log"), None);
        assert_eq!(log_number("000001.sst"), None);
        assert_eq!(file_number("000003.sst", TABLE_SUFFIX), Some(3));
    }

    fn small() -> Options {
        Options {
            memtable_limit: 200,
        }
    }

    #[test]
    fn flushes_the_memtable_to_sstables() {
        let mut storage = LsmStorage::open_with(MemDisk::new(), small()).unwrap();
        for i in 0..100u8 {
            storage.put(vec![b'k', i], vec![i; 10]).unwrap();
        }
        assert!(storage.delete(&[b'k', 0]).unwrap());
        assert!(storage.table_count() >= 1);
        let files = storage.disk_mut().list().unwrap();
        assert_eq!(
            files.iter().filter(|name| name.ends_with(".log")).count(),
            1,
            "{files:?}"
        );
        assert_eq!(
            files.iter().filter(|name| name.ends_with(".sst")).count(),
            storage.table_count(),
            "{files:?}"
        );
        assert!(files.contains(&"MANIFEST".to_string()));

        let mut storage = LsmStorage::open_with(storage.into_disk(), small()).unwrap();
        assert_eq!(storage.get(&[b'k', 0]).unwrap(), None);
        for i in 1..100u8 {
            assert_eq!(storage.get(&[b'k', i]).unwrap(), Some(vec![i; 10]));
        }
    }

    #[test]
    fn a_tombstone_hides_a_value_in_an_older_table() {
        let mut storage = LsmStorage::open_with(MemDisk::new(), small()).unwrap();
        storage.put(b"x".to_vec(), b"old".to_vec()).unwrap();
        while storage.table_count() == 0 {
            storage.put(b"filler".to_vec(), vec![0; 50]).unwrap();
        }
        assert!(storage.delete(b"x").unwrap());
        assert_eq!(storage.get(b"x").unwrap(), None);
        while storage.table_count() == 1 {
            storage.put(b"filler".to_vec(), vec![0; 50]).unwrap();
        }
        assert_eq!(storage.get(b"x").unwrap(), None);
        assert!(!storage.delete(b"x").unwrap());
    }

    #[test]
    fn compacts_four_tables_into_one() {
        let mut storage = LsmStorage::open_with(MemDisk::new(), small()).unwrap();
        storage.put(b"gone".to_vec(), b"1".to_vec()).unwrap();
        storage.put(b"kept".to_vec(), b"old".to_vec()).unwrap();
        while storage.table_count() < 2 {
            storage.put(b"filler".to_vec(), vec![1; 50]).unwrap();
        }
        assert!(storage.delete(b"gone").unwrap());
        storage.put(b"kept".to_vec(), b"new".to_vec()).unwrap();
        while storage.compaction_count() == 0 {
            assert!(storage.table_count() < COMPACTION_TRIGGER);
            storage.put(b"filler".to_vec(), vec![2; 50]).unwrap();
        }
        assert_eq!(storage.table_count(), 1);
        let ssts = |storage: &mut LsmStorage<MemDisk>| {
            let files = storage.disk_mut().list().unwrap();
            files
                .into_iter()
                .filter(|name| name.ends_with(".sst"))
                .count()
        };
        assert_eq!(ssts(&mut storage), 1, "old tables are deleted");

        // The merged table holds the newest values and no tombstones.
        let (_, table) = &storage.tables[0];
        let entries = table.entries(&mut storage.disk).unwrap();
        assert!(entries.iter().all(|(_, entry)| entry.is_some()));
        assert!(!entries.iter().any(|(key, _)| key == b"gone"));

        let mut storage = LsmStorage::open_with(storage.into_disk(), small()).unwrap();
        assert_eq!(storage.get(b"gone").unwrap(), None);
        assert_eq!(storage.get(b"kept").unwrap(), Some(b"new".to_vec()));
        assert_eq!(storage.get(b"filler").unwrap(), Some(vec![2; 50]));
    }

    #[test]
    fn opens_a_database_written_before_sstables_existed() {
        // Part 1 of milestone 2 wrote only 000001.log and no manifest.
        let mut disk = MemDisk::new();
        disk.create("000001.log").unwrap();
        disk.append("000001.log", &wal::encode_put(b"x", b"1"))
            .unwrap();
        let mut storage = LsmStorage::open(disk).unwrap();
        assert_eq!(storage.get(b"x").unwrap(), Some(b"1".to_vec()));
    }
}

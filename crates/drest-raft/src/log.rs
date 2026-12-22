//! What a Raft node keeps on disk: its current term, its vote, its log, the
//! cluster's configuration and its last snapshot.
//!
//! Term, vote and log live in one append-only file of records. A record is a
//! 12-byte header followed by a payload, as in the write-ahead log of the
//! LSM-tree:
//!
//! ```text
//! payload length: u32 LE | payload CRC32: u32 LE | header CRC32: u32 LE
//! payload: JSON
//! ```
//!
//! The header has its own checksum, so a damaged length is detected instead
//! of being mistaken for the end of the file.
//!
//! A change is appended and synced before the call returns, so a node never
//! acts on state that a power loss could take back. On open, the records are
//! replayed in order. A last record that is cut short or whose payload has a
//! wrong checksum, or a run of zero bytes up to the end of the file (which
//! some file systems leave after a power failure), was never synced, so
//! nobody acted on it: it is dropped and the file is cut there. Any other
//! damage is corruption, and open fails instead of guessing.
//!
//! The configuration a node uses is the latest one in its log, committed or
//! not; without one, that of its snapshot; without a snapshot, the initial
//! one, which the first members write when they are created. A node that joins
//! later starts with none. [`DurableState`] works it out again whenever the
//! log changes, so removing an entry brings the previous one back.
//!
//! The last snapshot lives in a second file, one record in the same format.
//! Saving a snapshot replaces that file, then rewrites the log without the
//! entries the snapshot covers. Each file is replaced by writing a new one,
//! syncing it, renaming it over the old one and syncing the directory, so a
//! power loss leaves the old file or the new one, never a mix.

use std::collections::BTreeMap;
use std::io;

use drest_core::{ClientId, Command, Configuration, Error, NodeId, Response, Session};
use drest_storage::{Disk, StorageError};
use serde::{Deserialize, Serialize};

/// The file that holds a node's term, vote and log.
pub const FILE: &str = "raft.log";
/// The file that holds a node's last snapshot.
pub const SNAPSHOT_FILE: &str = "raft.snapshot";

const HEADER: usize = 12;

/// One entry of the replicated log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// The term in which a leader created the entry.
    pub term: u64,
    /// The client operation. An entry with neither an operation nor a
    /// configuration is the empty entry a new leader appends to commit the
    /// entries of earlier terms.
    pub operation: Option<(Session, Command)>,
    /// The members of the cluster from this entry on, if it changes them.
    /// Never together with an operation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub configuration: Option<Configuration>,
}

impl Entry {
    /// The empty entry of a new leader.
    pub fn empty(term: u64) -> Self {
        Self {
            term,
            operation: None,
            configuration: None,
        }
    }

    /// An entry that carries a client operation.
    pub fn operation(term: u64, session: Session, command: Command) -> Self {
        Self {
            operation: Some((session, command)),
            ..Self::empty(term)
        }
    }

    /// An entry that changes the members of the cluster.
    pub fn configuration(term: u64, configuration: Configuration) -> Self {
        Self {
            configuration: Some(configuration),
            ..Self::empty(term)
        }
    }
}

/// A change to the durable state, as written in the log file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
enum Record {
    /// The members the cluster starts with. Only ever before any entry.
    Initial { configuration: Configuration },
    /// The current term and the vote cast in it.
    Vote {
        term: u64,
        voted_for: Option<NodeId>,
    },
    /// The log starts after the entry at `index`, of `term`, which a
    /// snapshot covers. Only ever the second record of a rewritten log.
    Base { index: u64, term: u64 },
    /// Removes every entry from `index` on.
    Truncate { index: u64 },
    /// Adds `entry` at the end of the log.
    Append { entry: Entry },
}

/// The answer a state machine gave to an operation, as a snapshot keeps it
/// for the client's session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SavedResult {
    Ok(Response),
    EmptyKey,
    KeyTooLong {
        len: usize,
    },
    ValueTooLarge {
        len: usize,
    },
    /// A storage error, kept as its message. The in-memory state machine
    /// of this milestone never fails, so none is expected.
    Storage(String),
}

impl SavedResult {
    /// The result to save for `result`.
    pub fn save(result: &Result<Response, Error>) -> Self {
        match result {
            Ok(response) => SavedResult::Ok(response.clone()),
            Err(Error::EmptyKey) => SavedResult::EmptyKey,
            Err(Error::KeyTooLong { len }) => SavedResult::KeyTooLong { len: *len },
            Err(Error::ValueTooLarge { len }) => SavedResult::ValueTooLarge { len: *len },
            Err(error) => SavedResult::Storage(error.to_string()),
        }
    }

    /// The result this saved one stands for.
    pub fn restore(&self) -> Result<Response, Error> {
        match self {
            SavedResult::Ok(response) => Ok(response.clone()),
            SavedResult::EmptyKey => Err(Error::EmptyKey),
            SavedResult::KeyTooLong { len } => Err(Error::KeyTooLong { len: *len }),
            SavedResult::ValueTooLarge { len } => Err(Error::ValueTooLarge { len: *len }),
            SavedResult::Storage(message) => {
                Err(Error::Storage(io::Error::other(message.clone()).into()))
            }
        }
    }
}

/// The state of a node's state machine after the entry at `index`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    /// The index of the last entry the snapshot covers.
    pub index: u64,
    /// The term of that entry.
    pub term: u64,
    /// Every key and its value, in key order.
    pub data: Vec<(Vec<u8>, Vec<u8>)>,
    /// For each client, the last operation applied and its answer.
    pub sessions: Vec<(ClientId, u64, SavedResult)>,
    /// The cluster's members as of the last entry the snapshot covers.
    pub configuration: Configuration,
}

/// The durable state of a Raft node, and the disk it lives on.
#[derive(Debug)]
pub struct DurableState<D> {
    disk: D,
    term: u64,
    voted_for: Option<NodeId>,
    /// The last snapshot saved, if any.
    snapshot: Option<Snapshot>,
    /// The log holds the entries after this index, which the snapshot
    /// covers; 0 without a snapshot.
    base_index: u64,
    /// The term of the entry at `base_index`; 0 without a snapshot.
    base_term: u64,
    /// Entry `base_index + i` of the log is `log[i - 1]`.
    log: Vec<Entry>,
    /// The configurations this node knows, by the index of the entry that
    /// set each: those in the log, and at `base_index` the one before them.
    /// Never empty.
    configurations: BTreeMap<u64, Configuration>,
}

impl<D: Disk> DurableState<D> {
    /// Reads the state from `disk`, creating an empty one if there is none.
    pub fn open(mut disk: D) -> Result<Self, StorageError> {
        let names = disk.list()?;
        // A new file that was never renamed into place was never in use.
        for name in [new_name(FILE), new_name(SNAPSHOT_FILE)] {
            if names.contains(&name) {
                disk.delete(&name)?;
                disk.sync_dir()?;
            }
        }
        if !names.iter().any(|name| name == FILE) {
            disk.create(FILE)?;
            disk.sync(FILE)?;
            disk.sync_dir()?;
        }
        let snapshot = if names.iter().any(|name| name == SNAPSHOT_FILE) {
            Some(read_snapshot(&mut disk)?)
        } else {
            None
        };
        let mut state = Self {
            disk,
            term: 0,
            voted_for: None,
            snapshot: None,
            base_index: 0,
            base_term: 0,
            log: Vec::new(),
            configurations: BTreeMap::from([(0, Configuration::default())]),
        };
        let bytes = state.disk.read(FILE)?;
        let mut offset = 0;
        while offset < bytes.len() {
            match decode(&bytes[offset..]) {
                Decoded::Record(record, len) => {
                    state.replay(record, offset)?;
                    offset += len;
                }
                Decoded::Torn => {
                    state.disk.truncate(FILE, offset as u64)?;
                    state.disk.sync(FILE)?;
                    break;
                }
                Decoded::Corrupt(reason) => {
                    return Err(corruption(format!("{FILE} at byte {offset}: {reason}")));
                }
            }
        }
        if let Some(snapshot) = snapshot {
            if snapshot.index < state.base_index {
                return Err(corruption(format!(
                    "{SNAPSHOT_FILE} ends at index {}, before the log starts at {}",
                    snapshot.index,
                    state.base_index + 1
                )));
            }
            if snapshot.index == state.base_index && snapshot.term != state.base_term {
                return Err(corruption(format!(
                    "{SNAPSHOT_FILE} ends at index {} of term {}, but the log says term {}",
                    snapshot.index, snapshot.term, state.base_term
                )));
            }
            // A power loss may have come between saving the snapshot and
            // rewriting the log: finish the job.
            let rewrite = snapshot.index > state.base_index;
            state.adopt(snapshot);
            if rewrite {
                state.rewrite_log()?;
            }
        } else if state.base_index > 0 {
            // The log is only ever cut after the snapshot is safely saved.
            return Err(corruption(format!(
                "{FILE} starts after index {}, but there is no {SNAPSHOT_FILE}",
                state.base_index
            )));
        }
        Ok(state)
    }

    /// The current term.
    pub fn term(&self) -> u64 {
        self.term
    }

    /// The node this node voted for in the current term, if any.
    pub fn voted_for(&self) -> Option<NodeId> {
        self.voted_for
    }

    /// The configuration this node uses: the latest it knows, committed or
    /// not. Empty for a node that has not heard from the cluster it joins.
    pub fn configuration(&self) -> &Configuration {
        self.latest_configuration().1
    }

    /// The index of the entry that set the configuration in use, or the
    /// snapshot's if the snapshot covers that entry, or 0.
    pub fn configuration_index(&self) -> u64 {
        *self.latest_configuration().0
    }

    /// Every configuration in force from the entry at `index` on: the one as
    /// of that entry, and those that entries after it set.
    pub fn configurations_from(&self, index: u64) -> impl Iterator<Item = &Configuration> {
        let later = self.configurations.range(index + 1..);
        std::iter::once(self.configuration_at(index)).chain(later.map(|(_, c)| c))
    }

    fn latest_configuration(&self) -> (&u64, &Configuration) {
        self.configurations
            .last_key_value()
            .expect("there is always a configuration")
    }

    /// The configuration as of the entry at `index`.
    ///
    /// # Panics
    ///
    /// If `index` is before the snapshot.
    pub fn configuration_at(&self, index: u64) -> &Configuration {
        self.configuration_entry_at(index).1
    }

    /// The configuration as of the entry at `index`, with the index that
    /// [`DurableState::configuration_index`] gives for it.
    ///
    /// # Panics
    ///
    /// If `index` is before the snapshot.
    pub fn configuration_entry_at(&self, index: u64) -> (u64, &Configuration) {
        self.configurations
            .range(..=index)
            .next_back()
            .map(|(&index, configuration)| (index, configuration))
            .expect("the snapshot does not cover the index")
    }

    /// Writes the members the cluster starts with, durably. For a new disk
    /// only: does nothing if the node holds entries or knows a configuration.
    pub fn initialize(&mut self, configuration: Configuration) -> Result<(), StorageError> {
        if self.last_index() != 0 || *self.configuration() != Configuration::default() {
            return Ok(());
        }
        let record = Record::Initial { configuration };
        self.write(std::slice::from_ref(&record))?;
        self.replay(record, usize::MAX)
    }

    /// The last snapshot saved, if any.
    pub fn snapshot(&self) -> Option<&Snapshot> {
        self.snapshot.as_ref()
    }

    /// The index of the last entry the snapshot covers, or 0.
    pub fn snapshot_index(&self) -> u64 {
        self.base_index
    }

    /// How many entries the log holds, after the snapshot.
    pub fn log_len(&self) -> usize {
        self.log.len()
    }

    /// The index of the last entry, or of the snapshot if the log after it
    /// is empty, or 0.
    pub fn last_index(&self) -> u64 {
        self.base_index + self.log.len() as u64
    }

    /// The term of the entry at `index`: the snapshot's term at its index,
    /// 0 for index 0, `None` before the snapshot or past the end.
    pub fn term_at(&self, index: u64) -> Option<u64> {
        if index == self.base_index {
            return Some(self.base_term);
        }
        if index < self.base_index {
            return None;
        }
        self.log
            .get((index - self.base_index) as usize - 1)
            .map(|e| e.term)
    }

    /// The term of the last entry, or of the snapshot, or 0.
    pub fn last_term(&self) -> u64 {
        self.log.last().map_or(self.base_term, |e| e.term)
    }

    /// The entry at `index`.
    ///
    /// # Panics
    ///
    /// If the log holds no entry at `index`.
    pub fn entry(&self, index: u64) -> &Entry {
        assert!(index > self.base_index, "entry {index} is in the snapshot");
        &self.log[(index - self.base_index) as usize - 1]
    }

    /// The entries from `from` on, at most `max` of them.
    ///
    /// # Panics
    ///
    /// If `from` is in the snapshot.
    pub fn entries_from(&self, from: u64, max: usize) -> Vec<Entry> {
        assert!(from > self.base_index, "entry {from} is in the snapshot");
        let start = (from - self.base_index) as usize - 1;
        self.log.iter().skip(start).take(max).cloned().collect()
    }

    /// Moves to `term` with `voted_for`, durably.
    pub fn set_vote(&mut self, term: u64, voted_for: Option<NodeId>) -> Result<(), StorageError> {
        self.write(&[Record::Vote { term, voted_for }])?;
        self.term = term;
        self.voted_for = voted_for;
        Ok(())
    }

    /// Removes every entry from `from` on, if `from` is given, then appends
    /// `entries`, durably, with one sync.
    ///
    /// # Panics
    ///
    /// If `from` is in the snapshot.
    pub fn replace_from(
        &mut self,
        from: Option<u64>,
        entries: &[Entry],
    ) -> Result<(), StorageError> {
        let mut records = Vec::with_capacity(entries.len() + 1);
        if let Some(index) = from {
            assert!(index > self.base_index, "entry {index} is in the snapshot");
            records.push(Record::Truncate { index });
        }
        records.extend(entries.iter().map(|entry| Record::Append {
            entry: entry.clone(),
        }));
        if records.is_empty() {
            return Ok(());
        }
        self.write(&records)?;
        for record in records {
            self.replay(record, usize::MAX)?;
        }
        Ok(())
    }

    /// Saves `snapshot` and cuts the log up to it, durably. The entries
    /// after it are kept if the log holds the snapshot's last entry;
    /// otherwise the log is emptied, as the snapshot replaces it.
    ///
    /// First the snapshot goes to a new file, synced and renamed over the
    /// old one; then the log is rewritten the same way. A power loss in
    /// between leaves the new snapshot with the old log, which [`open`]
    /// cuts in turn.
    ///
    /// [`open`]: DurableState::open
    ///
    /// # Panics
    ///
    /// If `snapshot` ends before the current one.
    pub fn save_snapshot(&mut self, snapshot: Snapshot) -> Result<(), StorageError> {
        assert!(
            snapshot.index >= self.base_index,
            "snapshot at {} is older than the one at {}",
            snapshot.index,
            self.base_index
        );
        let mut bytes = Vec::new();
        encode(&snapshot, &mut bytes);
        replace_file(&mut self.disk, SNAPSHOT_FILE, &bytes)?;
        self.adopt(snapshot);
        self.rewrite_log()
    }

    /// Makes `snapshot` the base of the log in memory.
    fn adopt(&mut self, snapshot: Snapshot) {
        if self.term_at(snapshot.index) == Some(snapshot.term) {
            let keep = (snapshot.index - self.base_index) as usize;
            self.log.drain(..keep);
            self.configurations = self.configurations.split_off(&(snapshot.index + 1));
        } else {
            self.log.clear();
            self.configurations.clear();
        }
        self.configurations
            .insert(snapshot.index, snapshot.configuration.clone());
        self.base_index = snapshot.index;
        self.base_term = snapshot.term;
        self.snapshot = Some(snapshot);
    }

    /// Writes the whole log anew, from the current base.
    fn rewrite_log(&mut self) -> Result<(), StorageError> {
        let mut bytes = Vec::new();
        encode(
            &Record::Vote {
                term: self.term,
                voted_for: self.voted_for,
            },
            &mut bytes,
        );
        encode(
            &Record::Base {
                index: self.base_index,
                term: self.base_term,
            },
            &mut bytes,
        );
        for entry in &self.log {
            encode(
                &Record::Append {
                    entry: entry.clone(),
                },
                &mut bytes,
            );
        }
        replace_file(&mut self.disk, FILE, &bytes)
    }

    fn write(&mut self, records: &[Record]) -> Result<(), StorageError> {
        let mut bytes = Vec::new();
        for record in records {
            encode(record, &mut bytes);
        }
        self.disk.append(FILE, &bytes)?;
        self.disk.sync(FILE)
    }

    /// Applies `record`, read at byte `offset` of the file, or written now
    /// if `offset` is `usize::MAX`.
    fn replay(&mut self, record: Record, offset: usize) -> Result<(), StorageError> {
        match record {
            Record::Vote { term, voted_for } => {
                self.term = term;
                self.voted_for = voted_for;
            }
            Record::Initial { configuration } => {
                if self.last_index() != 0 || *self.configuration() != Configuration::default() {
                    return Err(corruption(format!(
                        "{FILE} at byte {offset}: initial members after other records"
                    )));
                }
                self.configurations.insert(0, configuration);
            }
            Record::Base { index, term } => {
                if self.base_index != 0 || !self.log.is_empty() || offset == 0 {
                    return Err(corruption(format!(
                        "{FILE} at byte {offset}: a log base after other entries"
                    )));
                }
                self.base_index = index;
                self.base_term = term;
                // The snapshot, read after the log, says who the members
                // are here.
                self.configurations = BTreeMap::from([(index, Configuration::default())]);
            }
            Record::Truncate { index } => {
                if index <= self.base_index || index > self.last_index() + 1 {
                    return Err(corruption(format!(
                        "truncate at index {index} of a log from {} to {}",
                        self.base_index + 1,
                        self.last_index()
                    )));
                }
                self.log.truncate((index - self.base_index) as usize - 1);
                self.configurations.split_off(&index);
            }
            Record::Append { entry } => {
                let index = self.last_index() + 1;
                if let Some(configuration) = &entry.configuration {
                    self.configurations.insert(index, configuration.clone());
                }
                self.log.push(entry);
            }
        }
        Ok(())
    }
}

/// The name of the new copy of `name` while it is being written.
fn new_name(name: &str) -> String {
    format!("{name}.new")
}

/// Replaces file `name` with one holding `bytes`, so that a power loss at
/// any point leaves either the old file or the new one.
fn replace_file<D: Disk>(disk: &mut D, name: &str, bytes: &[u8]) -> Result<(), StorageError> {
    let new = new_name(name);
    disk.create(&new)?;
    disk.append(&new, bytes)?;
    disk.sync(&new)?;
    disk.rename(&new, name)?;
    disk.sync_dir()
}

/// Reads the snapshot file, which was synced before it got its name, so
/// any damage is corruption.
fn read_snapshot<D: Disk>(disk: &mut D) -> Result<Snapshot, StorageError> {
    let bytes = disk.read(SNAPSHOT_FILE)?;
    match decode(&bytes) {
        Decoded::Record(snapshot, len) if len == bytes.len() => Ok(snapshot),
        Decoded::Record(..) => Err(corruption(format!(
            "{SNAPSHOT_FILE}: bytes after the snapshot"
        ))),
        Decoded::Torn => Err(corruption(format!("{SNAPSHOT_FILE}: cut short"))),
        Decoded::Corrupt(reason) => Err(corruption(format!("{SNAPSHOT_FILE}: {reason}"))),
    }
}

enum Decoded<T> {
    Record(T, usize),
    Torn,
    Corrupt(String),
}

fn encode<T: Serialize>(record: &T, out: &mut Vec<u8>) {
    let payload = serde_json::to_vec(record).expect("records always serialize");
    let start = out.len();
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(&crc32fast::hash(&payload).to_le_bytes());
    let header_crc = crc32fast::hash(&out[start..]);
    out.extend_from_slice(&header_crc.to_le_bytes());
    out.extend_from_slice(&payload);
}

/// Decodes the record at the start of `bytes`, the rest of the file.
fn decode<T: for<'de> Deserialize<'de>>(bytes: &[u8]) -> Decoded<T> {
    if bytes.len() < HEADER {
        return Decoded::Torn;
    }
    let len = u32::from_le_bytes(bytes[0..4].try_into().expect("4 bytes")) as usize;
    let crc = u32::from_le_bytes(bytes[4..8].try_into().expect("4 bytes"));
    let header_crc = u32::from_le_bytes(bytes[8..12].try_into().expect("4 bytes"));
    if crc32fast::hash(&bytes[..8]) != header_crc {
        // Without a header to trust, only zeros up to the end can be told
        // apart from damage.
        return if bytes.iter().all(|&byte| byte == 0) {
            Decoded::Torn
        } else {
            Decoded::Corrupt("header checksum mismatch".into())
        };
    }
    let end = HEADER + len;
    if bytes.len() < end {
        return Decoded::Torn;
    }
    let payload = &bytes[HEADER..end];
    if crc32fast::hash(payload) != crc {
        // A bad last record was never synced; a bad record followed by
        // others was damaged after it was written.
        return if bytes.len() == end {
            Decoded::Torn
        } else {
            Decoded::Corrupt("checksum mismatch".into())
        };
    }
    match serde_json::from_slice(payload) {
        Ok(record) => Decoded::Record(record, end),
        Err(error) => Decoded::Corrupt(format!("unreadable record: {error}")),
    }
}

fn corruption(message: String) -> StorageError {
    StorageError::from(io::Error::new(io::ErrorKind::InvalidData, message))
}

#[cfg(test)]
mod tests {
    use drest_storage::MemDisk;

    use super::*;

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

    #[test]
    fn a_new_disk_gives_an_empty_state() {
        let state = DurableState::open(MemDisk::new()).unwrap();
        assert_eq!(
            (state.term(), state.voted_for(), state.last_index()),
            (0, None, 0)
        );
        assert_eq!(state.term_at(0), Some(0));
        assert_eq!(state.term_at(1), None);
        assert_eq!(state.last_term(), 0);
    }

    #[test]
    fn everything_written_survives_a_power_loss() {
        let mut disk = MemDisk::new();
        let mut state = DurableState::open(&mut disk).unwrap();
        state.set_vote(3, Some(2)).unwrap();
        state
            .replace_from(None, &[entry(1, 1), entry(2, 2), entry(3, 3)])
            .unwrap();
        state.replace_from(Some(2), &[entry(3, 4)]).unwrap();
        drop(state);
        disk.crash(|_| 0);

        let state = DurableState::open(&mut disk).unwrap();
        assert_eq!((state.term(), state.voted_for()), (3, Some(2)));
        assert_eq!(state.last_index(), 2);
        assert_eq!(state.entry(1), &entry(1, 1));
        assert_eq!(state.entry(2), &entry(3, 4));
        assert_eq!(state.entries_from(2, 10), [entry(3, 4)]);
        assert_eq!(state.entries_from(1, 1), [entry(1, 1)]);
        assert_eq!(state.last_term(), 3);
    }

    #[test]
    fn a_torn_last_record_is_dropped_and_cut_off() {
        let mut bytes = Vec::new();
        encode(&Record::Append { entry: entry(1, 1) }, &mut bytes);
        for keep in 1..bytes.len() {
            let mut disk = MemDisk::new();
            let mut state = DurableState::open(&mut disk).unwrap();
            state.set_vote(1, None).unwrap();
            drop(state);
            let synced = disk.file_len(FILE).unwrap();
            // A write that was never synced, cut short by a power loss.
            disk.append(FILE, &bytes).unwrap();
            disk.crash(|_| keep);

            let mut state = DurableState::open(&mut disk).unwrap();
            assert_eq!((state.term(), state.last_index()), (1, 0), "keep {keep}");
            assert_eq!(disk_len(&mut state), synced, "keep {keep}");
            // The file goes on cleanly after the cut.
            state.replace_from(None, &[entry(1, 2)]).unwrap();
            drop(state);
            let state = DurableState::open(&mut disk).unwrap();
            assert_eq!(state.entries_from(1, 10), [entry(1, 2)]);
        }
    }

    fn disk_len<D: Disk>(state: &mut DurableState<D>) -> usize {
        state.disk.read(FILE).unwrap().len()
    }

    #[test]
    fn a_damaged_record_before_others_is_corruption() {
        let mut disk = MemDisk::new();
        let mut state = DurableState::open(&mut disk).unwrap();
        state.set_vote(1, None).unwrap();
        state.set_vote(2, None).unwrap();
        drop(state);
        let mut bytes = disk.read(FILE).unwrap();
        bytes[HEADER + 2] ^= 0xff;
        disk.create(FILE).unwrap();
        disk.append(FILE, &bytes).unwrap();
        let error = DurableState::open(&mut disk).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    }

    /// A log of three synced records, and the byte where the last starts.
    fn three_records() -> (Vec<u8>, usize) {
        let mut bytes = Vec::new();
        encode(
            &Record::Vote {
                term: 1,
                voted_for: None,
            },
            &mut bytes,
        );
        encode(&Record::Append { entry: entry(1, 1) }, &mut bytes);
        let last = bytes.len();
        encode(&Record::Append { entry: entry(1, 2) }, &mut bytes);
        (bytes, last)
    }

    fn open_log(bytes: &[u8]) -> Result<DurableState<MemDisk>, StorageError> {
        let mut disk = MemDisk::new();
        disk.create(FILE).unwrap();
        disk.append(FILE, bytes).unwrap();
        disk.sync(FILE).unwrap();
        DurableState::open(disk)
    }

    #[test]
    fn any_damaged_byte_before_the_last_record_is_corruption() {
        let (bytes, last) = three_records();
        assert_eq!(open_log(&bytes).unwrap().last_index(), 2);
        for offset in 0..last {
            let mut damaged = bytes.clone();
            damaged[offset] ^= 0xff;
            match open_log(&damaged) {
                Err(error) => assert_eq!(error.kind(), io::ErrorKind::InvalidData),
                Ok(state) => panic!(
                    "byte {offset}: opened with {} of 2 entries",
                    state.last_index()
                ),
            }
        }
    }

    #[test]
    fn a_damaged_header_of_the_last_record_is_corruption() {
        let (bytes, last) = three_records();
        for offset in last..last + HEADER {
            let mut damaged = bytes.clone();
            damaged[offset] ^= 0xff;
            let error = open_log(&damaged).expect_err("a damaged header");
            assert_eq!(error.kind(), io::ErrorKind::InvalidData, "byte {offset}");
        }
    }

    #[test]
    fn a_last_record_with_a_damaged_payload_is_dropped() {
        let (bytes, last) = three_records();
        for offset in last + HEADER..bytes.len() {
            let mut damaged = bytes.clone();
            damaged[offset] ^= 0xff;
            let mut state = open_log(&damaged).unwrap();
            assert_eq!(state.last_index(), 1, "byte {offset}");
            assert_eq!(disk_len(&mut state), last, "byte {offset}");
        }
    }

    #[test]
    fn a_zero_filled_tail_is_an_interrupted_write() {
        let (bytes, _) = three_records();
        for zeros in [1, HEADER, HEADER + 30] {
            let mut padded = bytes.clone();
            padded.resize(bytes.len() + zeros, 0);
            let mut state = open_log(&padded).unwrap();
            assert_eq!(state.last_index(), 2, "{zeros} zero bytes");
            assert_eq!(disk_len(&mut state), bytes.len(), "{zeros} zero bytes");
        }
        // Zeros followed by data are not what an interrupted write leaves.
        let mut padded = bytes.clone();
        padded.resize(bytes.len() + HEADER, 0);
        padded.push(1);
        let error = open_log(&padded).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn a_cut_log_without_its_snapshot_is_corruption() {
        let mut disk = MemDisk::new();
        let mut state = DurableState::open(&mut disk).unwrap();
        let entries: Vec<Entry> = (0..3).map(|_| Entry::empty(1)).collect();
        state.replace_from(None, &entries).unwrap();
        state.save_snapshot(snapshot(2, 1)).unwrap();
        drop(state);
        disk.delete(SNAPSHOT_FILE).unwrap();
        let error = DurableState::open(&mut disk).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn a_snapshot_of_another_term_than_the_log_base_is_corruption() {
        let mut disk = MemDisk::new();
        let mut state = DurableState::open(&mut disk).unwrap();
        let entries: Vec<Entry> = (0..3).map(|_| Entry::empty(1)).collect();
        state.replace_from(None, &entries).unwrap();
        state.save_snapshot(snapshot(2, 1)).unwrap();
        drop(state);
        // Overwrite the snapshot with one claiming term 2 at the same index.
        replace_file(&mut disk, SNAPSHOT_FILE, &snapshot_bytes(&snapshot(2, 2))).unwrap();
        let error = DurableState::open(&mut disk).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    }

    fn snapshot(index: u64, term: u64) -> Snapshot {
        Snapshot {
            index,
            term,
            data: Vec::new(),
            sessions: Vec::new(),
            configuration: Configuration::default(),
        }
    }

    fn snapshot_bytes(snapshot: &Snapshot) -> Vec<u8> {
        let mut bytes = Vec::new();
        encode(snapshot, &mut bytes);
        bytes
    }

    #[test]
    fn a_truncation_past_the_end_is_corruption() {
        let mut disk = MemDisk::new();
        let mut bytes = Vec::new();
        encode(&Record::Truncate { index: 5 }, &mut bytes);
        disk.create(FILE).unwrap();
        disk.append(FILE, &bytes).unwrap();
        let error = DurableState::open(&mut disk).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    }
}

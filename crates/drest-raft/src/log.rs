//! What a Raft node keeps on disk: its current term, its vote and its log.
//!
//! Everything lives in one append-only file of records. Each record is a
//! 4-byte length, a 4-byte CRC32 of the payload and the payload, JSON
//! encoded. A change is appended and synced before the call returns, so a
//! node never acts on state that a power loss could take back. On open, the
//! records are replayed in order. A last record that is cut short or has a
//! wrong checksum was never synced, so nobody acted on it: it is dropped and
//! the file is cut there. A bad record anywhere else is corruption, and
//! open fails instead of guessing.

use std::io;

use drest_core::{Command, NodeId, Session};
use drest_storage::{Disk, StorageError};
use serde::{Deserialize, Serialize};

/// The file that holds a node's Raft state.
pub const FILE: &str = "raft.log";

const HEADER: usize = 8;

/// One entry of the replicated log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// The term in which a leader created the entry.
    pub term: u64,
    /// The client operation, or `None` for the empty entry a new leader
    /// appends to commit the entries of earlier terms.
    pub operation: Option<(Session, Command)>,
}

/// A change to the durable state, as written in the file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
enum Record {
    /// The current term and the vote cast in it.
    Vote {
        term: u64,
        voted_for: Option<NodeId>,
    },
    /// Removes every entry from `index` on.
    Truncate { index: u64 },
    /// Adds `entry` at the end of the log.
    Append { entry: Entry },
}

/// The durable state of a Raft node, and the disk it lives on.
#[derive(Debug)]
pub struct DurableState<D> {
    disk: D,
    term: u64,
    voted_for: Option<NodeId>,
    /// Entry `i` of the log is `log[i - 1]`; indices start at 1.
    log: Vec<Entry>,
}

impl<D: Disk> DurableState<D> {
    /// Reads the state from `disk`, creating an empty one if there is none.
    pub fn open(mut disk: D) -> Result<Self, StorageError> {
        let mut state = Self {
            disk: {
                if !disk.list()?.iter().any(|name| name == FILE) {
                    disk.create(FILE)?;
                    disk.sync(FILE)?;
                    disk.sync_dir()?;
                }
                disk
            },
            term: 0,
            voted_for: None,
            log: Vec::new(),
        };
        let bytes = state.disk.read(FILE)?;
        let mut offset = 0;
        while offset < bytes.len() {
            match decode(&bytes[offset..]) {
                Decoded::Record(record, len) => {
                    state.replay(record)?;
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

    /// The index of the last entry, or 0 if the log is empty.
    pub fn last_index(&self) -> u64 {
        self.log.len() as u64
    }

    /// The term of the entry at `index`: 0 for index 0, `None` past the end.
    pub fn term_at(&self, index: u64) -> Option<u64> {
        match index {
            0 => Some(0),
            i => self.log.get(i as usize - 1).map(|e| e.term),
        }
    }

    /// The term of the last entry, or 0 if the log is empty.
    pub fn last_term(&self) -> u64 {
        self.log.last().map_or(0, |e| e.term)
    }

    /// The entry at `index`.
    ///
    /// # Panics
    ///
    /// If there is no entry at `index`.
    pub fn entry(&self, index: u64) -> &Entry {
        &self.log[index as usize - 1]
    }

    /// The entries from `from` on, at most `max` of them.
    pub fn entries_from(&self, from: u64, max: usize) -> Vec<Entry> {
        let start = (from.max(1) - 1) as usize;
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
    pub fn replace_from(
        &mut self,
        from: Option<u64>,
        entries: &[Entry],
    ) -> Result<(), StorageError> {
        let mut records = Vec::with_capacity(entries.len() + 1);
        if let Some(index) = from {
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
            self.replay(record)?;
        }
        Ok(())
    }

    fn write(&mut self, records: &[Record]) -> Result<(), StorageError> {
        let mut bytes = Vec::new();
        for record in records {
            encode(record, &mut bytes);
        }
        self.disk.append(FILE, &bytes)?;
        self.disk.sync(FILE)
    }

    fn replay(&mut self, record: Record) -> Result<(), StorageError> {
        match record {
            Record::Vote { term, voted_for } => {
                self.term = term;
                self.voted_for = voted_for;
            }
            Record::Truncate { index } => {
                if index == 0 || index > self.last_index() + 1 {
                    return Err(corruption(format!(
                        "truncate at index {index} of a log of {} entries",
                        self.last_index()
                    )));
                }
                self.log.truncate(index as usize - 1);
            }
            Record::Append { entry } => self.log.push(entry),
        }
        Ok(())
    }
}

enum Decoded {
    Record(Record, usize),
    Torn,
    Corrupt(String),
}

fn encode(record: &Record, out: &mut Vec<u8>) {
    let payload = serde_json::to_vec(record).expect("records always serialize");
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(&crc32fast::hash(&payload).to_le_bytes());
    out.extend_from_slice(&payload);
}

/// Decodes the record at the start of `bytes`, the rest of the file.
fn decode(bytes: &[u8]) -> Decoded {
    if bytes.len() < HEADER {
        return Decoded::Torn;
    }
    let len = u32::from_le_bytes(bytes[0..4].try_into().expect("4 bytes")) as usize;
    let crc = u32::from_le_bytes(bytes[4..8].try_into().expect("4 bytes"));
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
        Entry {
            term,
            operation: Some((
                Session { client: 1, seq },
                Command::Put {
                    key: b"k".to_vec(),
                    value: seq.to_string().into_bytes(),
                },
            )),
        }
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
        for keep in 1..HEADER + 20 {
            let mut disk = MemDisk::new();
            let mut state = DurableState::open(&mut disk).unwrap();
            state.set_vote(1, None).unwrap();
            drop(state);
            let synced = disk.file_len(FILE).unwrap();
            // A write that was never synced, cut short by a power loss.
            let mut bytes = Vec::new();
            encode(&Record::Append { entry: entry(1, 1) }, &mut bytes);
            disk.append(FILE, &bytes).unwrap();
            disk.crash(|unsynced| keep.min(unsynced - 1));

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

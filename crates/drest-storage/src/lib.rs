//! Storage engines for Drest.
//!
//! A [`Storage`] keeps byte-string keys and values. Milestone 1 provides
//! [`MemStorage`], kept in memory; milestone 2 adds [`LsmStorage`], an
//! LSM-tree on disk that implements the same trait, so the rest of Drest
//! does not change. All file access goes through the [`Disk`] trait, so tests
//! and the simulator can replace the real file system with [`MemDisk`].

mod bloom;
mod bytes;
mod disk;
mod lsm;
mod manifest;
mod sstable;
mod wal;

use std::collections::BTreeMap;
use std::fmt;
use std::io;

pub use disk::{Disk, FsDisk, MemDisk};
pub use lsm::{LsmStorage, Options};

/// An error reported by a storage engine.
///
/// [`MemStorage`] never fails; engines that touch the disk report I/O errors
/// through this type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorageError {
    kind: io::ErrorKind,
    message: String,
}

impl StorageError {
    pub(crate) fn new(kind: io::ErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }

    /// Data on disk is damaged: a checksum does not match or a record
    /// cannot be decoded.
    pub(crate) fn corruption(message: impl Into<String>) -> Self {
        Self::new(io::ErrorKind::InvalidData, message)
    }

    /// The kind of I/O error behind this error.
    pub fn kind(&self) -> io::ErrorKind {
        self.kind
    }
}

impl fmt::Display for StorageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "storage error: {}", self.message)
    }
}

impl std::error::Error for StorageError {}

impl From<io::Error> for StorageError {
    fn from(error: io::Error) -> Self {
        Self {
            kind: error.kind(),
            message: error.to_string(),
        }
    }
}

/// A key-value storage engine over byte strings.
///
/// Implementations must be deterministic: the same sequence of calls always
/// leaves the same contents and returns the same results.
pub trait Storage {
    /// Returns the value stored under `key`, if any.
    ///
    /// Takes `&mut self` because reading may change internal state in an
    /// on-disk engine, such as a block cache or a simulated disk.
    fn get(&mut self, key: &[u8]) -> Result<Option<Vec<u8>>, StorageError>;

    /// Stores `value` under `key`, replacing any previous value.
    fn put(&mut self, key: Vec<u8>, value: Vec<u8>) -> Result<(), StorageError>;

    /// Removes `key`. Returns whether the key was present.
    fn delete(&mut self, key: &[u8]) -> Result<bool, StorageError>;
}

/// A storage engine that keeps everything in memory.
///
/// Backed by a [`BTreeMap`], so iteration is always in key order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MemStorage {
    entries: BTreeMap<Vec<u8>, Vec<u8>>,
}

impl MemStorage {
    /// Creates an empty storage.
    pub fn new() -> Self {
        Self::default()
    }

    /// Iterates over all entries in key order.
    pub fn iter(&self) -> impl Iterator<Item = (&[u8], &[u8])> {
        self.entries
            .iter()
            .map(|(key, value)| (key.as_slice(), value.as_slice()))
    }

    /// Number of stored keys.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether no key is stored.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

impl Storage for MemStorage {
    fn get(&mut self, key: &[u8]) -> Result<Option<Vec<u8>>, StorageError> {
        Ok(self.entries.get(key).cloned())
    }

    fn put(&mut self, key: Vec<u8>, value: Vec<u8>) -> Result<(), StorageError> {
        self.entries.insert(key, value);
        Ok(())
    }

    fn delete(&mut self, key: &[u8]) -> Result<bool, StorageError> {
        Ok(self.entries.remove(key).is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starts_empty() {
        let mut storage = MemStorage::new();
        assert!(storage.is_empty());
        assert_eq!(storage.get(b"x").unwrap(), None);
    }

    #[test]
    fn put_then_get_returns_the_value() {
        let mut storage = MemStorage::new();
        storage.put(b"x".to_vec(), b"1".to_vec()).unwrap();
        assert_eq!(storage.get(b"x").unwrap(), Some(b"1".to_vec()));
    }

    #[test]
    fn put_replaces_the_previous_value() {
        let mut storage = MemStorage::new();
        storage.put(b"x".to_vec(), b"1".to_vec()).unwrap();
        storage.put(b"x".to_vec(), b"2".to_vec()).unwrap();
        assert_eq!(storage.get(b"x").unwrap(), Some(b"2".to_vec()));
        assert_eq!(storage.len(), 1);
    }

    #[test]
    fn delete_reports_whether_the_key_existed() {
        let mut storage = MemStorage::new();
        storage.put(b"x".to_vec(), b"1".to_vec()).unwrap();
        assert!(storage.delete(b"x").unwrap());
        assert!(!storage.delete(b"x").unwrap());
        assert_eq!(storage.get(b"x").unwrap(), None);
    }

    #[test]
    fn iterates_in_key_order() {
        let mut storage = MemStorage::new();
        for key in [b"c", b"a", b"b"] {
            storage.put(key.to_vec(), key.to_vec()).unwrap();
        }
        let keys: Vec<&[u8]> = storage.iter().map(|(key, _)| key).collect();
        assert_eq!(keys, [b"a", b"b", b"c"]);
    }

    #[test]
    fn converts_io_errors() {
        let error = StorageError::from(io::Error::new(io::ErrorKind::NotFound, "missing file"));
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
        assert_eq!(error.to_string(), "storage error: missing file");
    }
}

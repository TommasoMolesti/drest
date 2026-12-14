//! Simulated disks that outlive the nodes using them.

use std::cell::RefCell;
use std::rc::Rc;

use drest_storage::{Disk, MemDisk, StorageError};

/// A handle to a node's simulated disk.
///
/// The node's storage engine owns one handle and the simulator keeps
/// another, so the disk survives when the simulator throws the node away in
/// a crash, and can be crashed itself. Everything runs on one thread, so a
/// `RefCell` is enough.
#[derive(Debug, Clone, Default)]
pub struct SimDisk(Rc<RefCell<MemDisk>>);

impl SimDisk {
    /// Creates an empty disk.
    pub fn new() -> Self {
        Self::default()
    }

    /// Runs `f` on the underlying [`MemDisk`], for example to crash it.
    pub fn with<T>(&self, f: impl FnOnce(&mut MemDisk) -> T) -> T {
        f(&mut self.0.borrow_mut())
    }
}

impl Disk for SimDisk {
    fn list(&mut self) -> Result<Vec<String>, StorageError> {
        self.0.borrow_mut().list()
    }

    fn create(&mut self, name: &str) -> Result<(), StorageError> {
        self.0.borrow_mut().create(name)
    }

    fn append(&mut self, name: &str, data: &[u8]) -> Result<(), StorageError> {
        self.0.borrow_mut().append(name, data)
    }

    fn read(&mut self, name: &str) -> Result<Vec<u8>, StorageError> {
        self.0.borrow_mut().read(name)
    }

    fn read_at(&mut self, name: &str, offset: u64, len: usize) -> Result<Vec<u8>, StorageError> {
        self.0.borrow_mut().read_at(name, offset, len)
    }

    fn truncate(&mut self, name: &str, len: u64) -> Result<(), StorageError> {
        self.0.borrow_mut().truncate(name, len)
    }

    fn sync(&mut self, name: &str) -> Result<(), StorageError> {
        self.0.borrow_mut().sync(name)
    }

    fn rename(&mut self, from: &str, to: &str) -> Result<(), StorageError> {
        self.0.borrow_mut().rename(from, to)
    }

    fn delete(&mut self, name: &str) -> Result<(), StorageError> {
        self.0.borrow_mut().delete(name)
    }

    fn sync_dir(&mut self) -> Result<(), StorageError> {
        self.0.borrow_mut().sync_dir()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_handle_sees_the_same_files() {
        let disk = SimDisk::new();
        let mut handle = disk.clone();
        handle.create("a").unwrap();
        handle.append("a", b"xyz").unwrap();
        assert_eq!(disk.with(|d| d.file_len("a")), Some(3));
    }
}

//! File access for storage engines.
//!
//! A [`Disk`] is a flat directory of named files. [`FsDisk`] uses the real
//! file system; [`MemDisk`] keeps files in memory and can simulate failures
//! and crashes.

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::PathBuf;

use crate::StorageError;

/// A flat directory of files.
///
/// Data appended to a file is durable only after [`Disk::sync`] on that file.
/// Creating, renaming and deleting files is durable only after
/// [`Disk::sync_dir`]. A crash may lose anything that is not durable.
pub trait Disk {
    /// Names of all files, in sorted order.
    fn list(&mut self) -> Result<Vec<String>, StorageError>;

    /// Creates an empty file, replacing any file with the same name.
    fn create(&mut self, name: &str) -> Result<(), StorageError>;

    /// Appends `data` to the end of a file.
    fn append(&mut self, name: &str, data: &[u8]) -> Result<(), StorageError>;

    /// Reads a whole file.
    fn read(&mut self, name: &str) -> Result<Vec<u8>, StorageError>;

    /// Reads `len` bytes of a file starting at `offset`. Fails if the file
    /// is shorter.
    fn read_at(&mut self, name: &str, offset: u64, len: usize) -> Result<Vec<u8>, StorageError>;

    /// Cuts a file down to `len` bytes.
    fn truncate(&mut self, name: &str, len: u64) -> Result<(), StorageError>;

    /// Makes the contents of a file durable.
    fn sync(&mut self, name: &str) -> Result<(), StorageError>;

    /// Renames a file, replacing any file named `to`.
    fn rename(&mut self, from: &str, to: &str) -> Result<(), StorageError>;

    /// Deletes a file.
    fn delete(&mut self, name: &str) -> Result<(), StorageError>;

    /// Makes creations, renames and deletions durable.
    fn sync_dir(&mut self) -> Result<(), StorageError>;
}

/// Lets a function that takes a disk by value work on a borrowed one, as
/// `std::io::Write` does for `&mut W`.
impl<D: Disk + ?Sized> Disk for &mut D {
    fn list(&mut self) -> Result<Vec<String>, StorageError> {
        (**self).list()
    }

    fn create(&mut self, name: &str) -> Result<(), StorageError> {
        (**self).create(name)
    }

    fn append(&mut self, name: &str, data: &[u8]) -> Result<(), StorageError> {
        (**self).append(name, data)
    }

    fn read(&mut self, name: &str) -> Result<Vec<u8>, StorageError> {
        (**self).read(name)
    }

    fn read_at(&mut self, name: &str, offset: u64, len: usize) -> Result<Vec<u8>, StorageError> {
        (**self).read_at(name, offset, len)
    }

    fn truncate(&mut self, name: &str, len: u64) -> Result<(), StorageError> {
        (**self).truncate(name, len)
    }

    fn sync(&mut self, name: &str) -> Result<(), StorageError> {
        (**self).sync(name)
    }

    fn rename(&mut self, from: &str, to: &str) -> Result<(), StorageError> {
        (**self).rename(from, to)
    }

    fn delete(&mut self, name: &str) -> Result<(), StorageError> {
        (**self).delete(name)
    }

    fn sync_dir(&mut self) -> Result<(), StorageError> {
        (**self).sync_dir()
    }
}

/// Accepts only plain file names: ASCII letters, digits, `.`, `_` and `-`,
/// not starting with a dot. This keeps every file inside the directory.
fn check_name(name: &str) -> Result<(), StorageError> {
    let valid = !name.is_empty()
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'));
    if valid {
        Ok(())
    } else {
        Err(StorageError::new(
            io::ErrorKind::InvalidInput,
            format!("invalid file name {name:?}"),
        ))
    }
}

fn not_found(name: &str) -> StorageError {
    StorageError::new(io::ErrorKind::NotFound, format!("no file named {name:?}"))
}

/// A [`Disk`] backed by a directory of the real file system.
#[derive(Debug, Clone)]
pub struct FsDisk {
    dir: PathBuf,
}

impl FsDisk {
    /// Opens `dir`, creating it if it does not exist.
    pub fn open(dir: impl Into<PathBuf>) -> Result<Self, StorageError> {
        let dir = dir.into();
        fs::create_dir_all(&dir)?;
        Ok(Self { dir })
    }

    fn path(&self, name: &str) -> Result<PathBuf, StorageError> {
        check_name(name)?;
        Ok(self.dir.join(name))
    }
}

impl Disk for FsDisk {
    fn list(&mut self) -> Result<Vec<String>, StorageError> {
        let mut names = Vec::new();
        for entry in fs::read_dir(&self.dir)? {
            let entry = entry?;
            if !entry.file_type()?.is_file() {
                continue;
            }
            if let Some(name) = entry.file_name().to_str()
                && check_name(name).is_ok()
            {
                names.push(name.to_string());
            }
        }
        names.sort();
        Ok(names)
    }

    fn create(&mut self, name: &str) -> Result<(), StorageError> {
        File::create(self.path(name)?)?;
        Ok(())
    }

    fn append(&mut self, name: &str, data: &[u8]) -> Result<(), StorageError> {
        let mut file = OpenOptions::new().append(true).open(self.path(name)?)?;
        file.write_all(data)?;
        Ok(())
    }

    fn read(&mut self, name: &str) -> Result<Vec<u8>, StorageError> {
        Ok(fs::read(self.path(name)?)?)
    }

    fn read_at(&mut self, name: &str, offset: u64, len: usize) -> Result<Vec<u8>, StorageError> {
        let mut file = File::open(self.path(name)?)?;
        file.seek(SeekFrom::Start(offset))?;
        let mut buffer = vec![0; len];
        file.read_exact(&mut buffer)?;
        Ok(buffer)
    }

    fn truncate(&mut self, name: &str, len: u64) -> Result<(), StorageError> {
        let file = OpenOptions::new().write(true).open(self.path(name)?)?;
        file.set_len(len)?;
        Ok(())
    }

    fn sync(&mut self, name: &str) -> Result<(), StorageError> {
        let file = OpenOptions::new().write(true).open(self.path(name)?)?;
        file.sync_all()?;
        Ok(())
    }

    fn rename(&mut self, from: &str, to: &str) -> Result<(), StorageError> {
        fs::rename(self.path(from)?, self.path(to)?)?;
        Ok(())
    }

    fn delete(&mut self, name: &str) -> Result<(), StorageError> {
        fs::remove_file(self.path(name)?)?;
        Ok(())
    }

    fn sync_dir(&mut self) -> Result<(), StorageError> {
        // On Unix a directory is synced like a file. Other systems have no
        // portable way to do it, and creating a file there is durable once
        // the file itself is synced.
        #[cfg(unix)]
        File::open(&self.dir)?.sync_all()?;
        Ok(())
    }
}

/// The contents of one file, as written and as last made durable.
#[derive(Debug, Clone, Default)]
struct MemFile {
    data: Vec<u8>,
    synced: Vec<u8>,
}

/// A [`Disk`] kept in memory, for tests and the simulator.
///
/// It can be told to fail after a number of operations, and it can crash:
/// [`MemDisk::crash`] throws away what was not made durable, as a power
/// failure would.
#[derive(Debug, Clone, Default)]
pub struct MemDisk {
    /// Every file ever created; names point into this list.
    files: Vec<MemFile>,
    names: BTreeMap<String, usize>,
    durable_names: BTreeMap<String, usize>,
    fail_after: Option<u64>,
    failed: bool,
}

fn simulated_failure() -> StorageError {
    StorageError::new(io::ErrorKind::Other, "simulated disk failure")
}

impl MemDisk {
    /// Creates an empty disk.
    pub fn new() -> Self {
        Self::default()
    }

    /// Makes the disk fail: after `ops` more operations that change it
    /// succeed, the next one fails, and so does every operation after it
    /// until [`MemDisk::crash`]. `None` turns this off.
    ///
    /// A failing append may still have written its data, unsynced, so a
    /// crash may keep part of it.
    pub fn fail_after(&mut self, ops: Option<u64>) {
        self.fail_after = ops;
    }

    /// Whether the disk has failed and is waiting for a crash.
    pub fn has_failed(&self) -> bool {
        self.failed
    }

    /// Simulates a crash and a restart of the machine.
    ///
    /// The directory goes back to its last synced state. Each file keeps its
    /// synced contents; if it was only appended to since, it also keeps the
    /// first `keep_unsynced(n)` of its `n` unsynced bytes, as a disk may
    /// write part of a pending write before power is lost. Failures are
    /// turned off.
    pub fn crash(&mut self, mut keep_unsynced: impl FnMut(usize) -> usize) {
        self.names = self.durable_names.clone();
        for file in &mut self.files {
            if file.data.starts_with(&file.synced) {
                let unsynced = file.data.len() - file.synced.len();
                let kept = keep_unsynced(unsynced).min(unsynced);
                file.data.truncate(file.synced.len() + kept);
            } else {
                file.data = file.synced.clone();
            }
            file.synced = file.data.clone();
        }
        self.failed = false;
        self.fail_after = None;
    }

    /// Simulates the process dying while the machine stays up: the
    /// operating system keeps everything written so far, synced or not, so
    /// nothing is lost. Failures are turned off.
    pub fn restart_process(&mut self) {
        self.failed = false;
        self.fail_after = None;
    }

    /// Inverts every bit of the byte at `offset` in a file, durably, to
    /// simulate corruption on the medium.
    ///
    /// # Panics
    ///
    /// If the file does not exist or is shorter than `offset + 1` bytes.
    pub fn corrupt_byte(&mut self, name: &str, offset: usize) {
        let file = &mut self.files[self.names[name]];
        file.data[offset] ^= 0xff;
        if offset < file.synced.len() {
            file.synced[offset] ^= 0xff;
        }
    }

    /// Size of a file in bytes, if it exists.
    pub fn file_len(&self, name: &str) -> Option<usize> {
        self.names.get(name).map(|&id| self.files[id].data.len())
    }

    /// Checks that the disk has not failed.
    fn check(&self) -> Result<(), StorageError> {
        if self.failed {
            Err(simulated_failure())
        } else {
            Ok(())
        }
    }

    /// Starts an operation that changes the disk. Returns `Ok(true)` if this
    /// is the operation that fails.
    fn begin_change(&mut self) -> Result<bool, StorageError> {
        self.check()?;
        match &mut self.fail_after {
            Some(0) => {
                self.failed = true;
                Ok(true)
            }
            Some(remaining) => {
                *remaining -= 1;
                Ok(false)
            }
            None => Ok(false),
        }
    }

    fn file(&self, name: &str) -> Result<&MemFile, StorageError> {
        check_name(name)?;
        let id = *self.names.get(name).ok_or_else(|| not_found(name))?;
        Ok(&self.files[id])
    }

    fn file_mut(&mut self, name: &str) -> Result<&mut MemFile, StorageError> {
        check_name(name)?;
        let id = *self.names.get(name).ok_or_else(|| not_found(name))?;
        Ok(&mut self.files[id])
    }
}

impl Disk for MemDisk {
    fn list(&mut self) -> Result<Vec<String>, StorageError> {
        self.check()?;
        Ok(self.names.keys().cloned().collect())
    }

    fn create(&mut self, name: &str) -> Result<(), StorageError> {
        check_name(name)?;
        if self.begin_change()? {
            return Err(simulated_failure());
        }
        match self.names.get(name) {
            Some(&id) => self.files[id].data.clear(),
            None => {
                self.files.push(MemFile::default());
                self.names.insert(name.to_string(), self.files.len() - 1);
            }
        }
        Ok(())
    }

    fn append(&mut self, name: &str, data: &[u8]) -> Result<(), StorageError> {
        self.file(name)?;
        let fails = self.begin_change()?;
        self.file_mut(name)?.data.extend_from_slice(data);
        if fails {
            return Err(simulated_failure());
        }
        Ok(())
    }

    fn read(&mut self, name: &str) -> Result<Vec<u8>, StorageError> {
        self.check()?;
        Ok(self.file(name)?.data.clone())
    }

    fn read_at(&mut self, name: &str, offset: u64, len: usize) -> Result<Vec<u8>, StorageError> {
        self.check()?;
        let data = &self.file(name)?.data;
        usize::try_from(offset)
            .ok()
            .and_then(|start| data.get(start..start.checked_add(len)?))
            .map(<[u8]>::to_vec)
            .ok_or_else(|| {
                StorageError::new(
                    io::ErrorKind::UnexpectedEof,
                    format!("{name:?} has no {len} bytes at offset {offset}"),
                )
            })
    }

    fn truncate(&mut self, name: &str, len: u64) -> Result<(), StorageError> {
        self.file(name)?;
        if self.begin_change()? {
            return Err(simulated_failure());
        }
        let len = usize::try_from(len).map_err(|_| simulated_failure())?;
        self.file_mut(name)?.data.resize(len, 0);
        Ok(())
    }

    fn sync(&mut self, name: &str) -> Result<(), StorageError> {
        self.file(name)?;
        if self.begin_change()? {
            return Err(simulated_failure());
        }
        let file = self.file_mut(name)?;
        file.synced = file.data.clone();
        Ok(())
    }

    fn rename(&mut self, from: &str, to: &str) -> Result<(), StorageError> {
        check_name(to)?;
        self.file(from)?;
        if self.begin_change()? {
            return Err(simulated_failure());
        }
        let id = self.names.remove(from).ok_or_else(|| not_found(from))?;
        self.names.insert(to.to_string(), id);
        Ok(())
    }

    fn delete(&mut self, name: &str) -> Result<(), StorageError> {
        self.file(name)?;
        if self.begin_change()? {
            return Err(simulated_failure());
        }
        self.names.remove(name);
        Ok(())
    }

    fn sync_dir(&mut self) -> Result<(), StorageError> {
        if self.begin_change()? {
            return Err(simulated_failure());
        }
        self.durable_names = self.names.clone();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keep_none(_: usize) -> usize {
        0
    }

    fn keep_all(unsynced: usize) -> usize {
        unsynced
    }

    #[test]
    fn rejects_names_that_leave_the_directory() {
        let mut disk = MemDisk::new();
        for name in ["", ".hidden", "../x", "a/b", "a b"] {
            assert!(disk.create(name).is_err(), "{name:?}");
        }
        disk.create("000001.log").unwrap();
    }

    #[test]
    fn read_at_reads_a_range() {
        let mut disk = MemDisk::new();
        disk.create("f").unwrap();
        disk.append("f", b"hello world").unwrap();
        assert_eq!(disk.read_at("f", 6, 5).unwrap(), b"world");
        assert_eq!(disk.read_at("f", 11, 0).unwrap(), b"");
        assert!(disk.read_at("f", 6, 6).is_err());
        assert!(disk.read_at("f", u64::MAX, 1).is_err());
    }

    #[test]
    fn crash_loses_unsynced_appends() {
        let mut disk = MemDisk::new();
        disk.create("f").unwrap();
        disk.sync_dir().unwrap();
        disk.append("f", b"durable").unwrap();
        disk.sync("f").unwrap();
        disk.append("f", b" lost").unwrap();
        disk.crash(keep_none);
        assert_eq!(disk.read("f").unwrap(), b"durable");
    }

    #[test]
    fn crash_may_keep_a_prefix_of_unsynced_appends() {
        let mut disk = MemDisk::new();
        disk.create("f").unwrap();
        disk.sync_dir().unwrap();
        disk.append("f", b"abcdef").unwrap();
        disk.crash(|unsynced| {
            assert_eq!(unsynced, 6);
            2
        });
        assert_eq!(disk.read("f").unwrap(), b"ab");
    }

    #[test]
    fn crash_undoes_unsynced_directory_changes() {
        let mut disk = MemDisk::new();
        disk.create("kept").unwrap();
        disk.sync("kept").unwrap();
        disk.sync_dir().unwrap();
        disk.create("new").unwrap();
        disk.rename("kept", "renamed").unwrap();
        disk.crash(keep_all);
        assert_eq!(disk.list().unwrap(), ["kept"]);
    }

    #[test]
    fn crash_undoes_unsynced_truncation() {
        let mut disk = MemDisk::new();
        disk.create("f").unwrap();
        disk.sync_dir().unwrap();
        disk.append("f", b"abc").unwrap();
        disk.sync("f").unwrap();
        disk.truncate("f", 1).unwrap();
        disk.crash(keep_all);
        assert_eq!(disk.read("f").unwrap(), b"abc");
    }

    #[test]
    fn fails_after_the_given_number_of_changes() {
        let mut disk = MemDisk::new();
        disk.create("f").unwrap();
        disk.fail_after(Some(1));
        disk.append("f", b"a").unwrap();
        assert!(disk.append("f", b"b").is_err());
        assert!(disk.has_failed());
        assert!(disk.read("f").is_err(), "a failed disk refuses everything");
        disk.crash(keep_all);
        assert!(!disk.has_failed());
    }

    #[test]
    fn a_failing_append_may_leave_part_of_its_data() {
        let mut disk = MemDisk::new();
        disk.create("f").unwrap();
        disk.sync_dir().unwrap();
        disk.fail_after(Some(0));
        assert!(disk.append("f", b"xyz").is_err());
        disk.crash(|_| 1);
        assert_eq!(disk.read("f").unwrap(), b"x");
    }

    #[test]
    fn corrupt_byte_flips_the_durable_data() {
        let mut disk = MemDisk::new();
        disk.create("f").unwrap();
        disk.sync_dir().unwrap();
        disk.append("f", &[0x0f]).unwrap();
        disk.sync("f").unwrap();
        disk.corrupt_byte("f", 0);
        disk.crash(keep_none);
        assert_eq!(disk.read("f").unwrap(), [0xf0]);
    }

    #[test]
    fn fs_disk_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let mut disk = FsDisk::open(dir.path().join("db")).unwrap();
        disk.create("b").unwrap();
        disk.create("a").unwrap();
        disk.append("a", b"hello").unwrap();
        disk.append("a", b" world").unwrap();
        disk.sync("a").unwrap();
        disk.sync_dir().unwrap();
        assert_eq!(disk.read("a").unwrap(), b"hello world");
        assert_eq!(disk.read_at("a", 6, 5).unwrap(), b"world");
        assert!(disk.read_at("a", 6, 6).is_err());
        disk.truncate("a", 5).unwrap();
        assert_eq!(disk.read("a").unwrap(), b"hello");
        disk.rename("a", "c").unwrap();
        disk.delete("b").unwrap();
        assert_eq!(disk.list().unwrap(), ["c"]);
        assert!(disk.read("../c").is_err());
    }
}

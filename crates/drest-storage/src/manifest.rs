//! The manifest: which SSTables are live and which log is current.
//!
//! ```text
//! magic "DRESTMF1" | next file number u64 | log number u64
//! | table count u32 | table numbers u64, oldest first | CRC32 u32
//! ```
//!
//! It is never edited in place: a new version is written to a temporary
//! file, synced, and renamed over the old one, so after a crash the engine
//! sees either the old version or the new one, never a mix.

use crate::bytes::{Reader, check_crc};
use crate::{Disk, StorageError};

pub(crate) const NAME: &str = "MANIFEST";
pub(crate) const TEMP: &str = "MANIFEST.tmp";
const MAGIC: &[u8; 8] = b"DRESTMF1";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Manifest {
    /// The next number free for a new file.
    pub(crate) next_file: u64,
    /// Logs numbered below this one are already in SSTables.
    pub(crate) log: u64,
    /// Live SSTables, oldest first.
    pub(crate) tables: Vec<u64>,
}

impl Manifest {
    fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&self.next_file.to_le_bytes());
        out.extend_from_slice(&self.log.to_le_bytes());
        out.extend_from_slice(&(self.tables.len() as u32).to_le_bytes());
        for table in &self.tables {
            out.extend_from_slice(&table.to_le_bytes());
        }
        let crc = crc32fast::hash(&out);
        out.extend_from_slice(&crc.to_le_bytes());
        out
    }

    fn decode(bytes: &[u8]) -> Result<Self, StorageError> {
        let body_len = bytes
            .len()
            .checked_sub(4)
            .ok_or_else(|| StorageError::corruption("manifest is truncated"))?;
        let (body, crc) = bytes.split_at(body_len);
        check_crc(
            body,
            u32::from_le_bytes(crc.try_into().expect("four bytes")),
            "manifest",
        )?;
        let mut reader = Reader::new(body, "manifest");
        if reader.take(8)? != MAGIC {
            return Err(StorageError::corruption(
                "manifest has a wrong magic number",
            ));
        }
        let next_file = reader.u64()?;
        let log = reader.u64()?;
        let count = reader.u32()?;
        let tables = (0..count)
            .map(|_| reader.u64())
            .collect::<Result<Vec<_>, _>>()?;
        reader.finish()?;
        Ok(Self {
            next_file,
            log,
            tables,
        })
    }

    /// Reads the manifest, if the database has one.
    pub(crate) fn read<D: Disk + ?Sized>(
        disk: &mut D,
        names: &[String],
    ) -> Result<Option<Self>, StorageError> {
        if !names.iter().any(|name| name == NAME) {
            return Ok(None);
        }
        Self::decode(&disk.read(NAME)?).map(Some)
    }

    /// Replaces the manifest atomically and durably.
    pub(crate) fn write<D: Disk + ?Sized>(&self, disk: &mut D) -> Result<(), StorageError> {
        disk.create(TEMP)?;
        disk.append(TEMP, &self.encode())?;
        disk.sync(TEMP)?;
        disk.rename(TEMP, NAME)?;
        disk.sync_dir()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MemDisk;

    #[test]
    fn round_trip_and_every_flipped_byte_is_detected() {
        let manifest = Manifest {
            next_file: 9,
            log: 8,
            tables: vec![2, 5, 7],
        };
        let bytes = manifest.encode();
        assert_eq!(Manifest::decode(&bytes).unwrap(), manifest);
        for offset in 0..bytes.len() {
            let mut damaged = bytes.clone();
            damaged[offset] ^= 0xff;
            assert!(Manifest::decode(&damaged).is_err(), "byte {offset}");
        }
    }

    #[test]
    fn a_crash_before_the_directory_sync_keeps_the_old_version() {
        let mut disk = MemDisk::new();
        let old = Manifest {
            next_file: 2,
            log: 1,
            tables: vec![],
        };
        old.write(&mut disk).unwrap();
        let new = Manifest {
            next_file: 4,
            log: 3,
            tables: vec![2],
        };
        disk.fail_after(Some(3));
        assert!(new.write(&mut disk).is_err());
        disk.crash(|unsynced| unsynced);
        let names = disk.list().unwrap();
        assert_eq!(Manifest::read(&mut disk, &names).unwrap(), Some(old));
    }
}

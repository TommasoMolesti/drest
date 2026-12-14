//! SSTables: immutable files of sorted keys, written when the memtable is
//! flushed.
//!
//! ```text
//! block*    entries, then CRC32 of the block (u32 LE)
//!           entry: key length u32 | tag u8 (0 value, 1 tombstone) | value length u32 | key | value
//! index     count u32, then per block: first key (u32 length + bytes) | offset u64 | length u32
//! bloom     number of hashes u32 | bits
//! footer    index offset u64 | index length u32 | index CRC32 u32
//!           | bloom offset u64 | bloom length u32 | bloom CRC32 u32
//!           | footer CRC32 u32 | magic "DRESTSST"
//! ```
//!
//! Integers are little-endian. A block is closed once it reaches about
//! 4 KiB, so a lookup reads one block.

use std::collections::BTreeMap;

use crate::bloom::Bloom;
use crate::bytes::{Reader, check_crc, put_sized};
use crate::{Disk, StorageError};

const BLOCK_SIZE: usize = 4096;
const MAGIC: &[u8; 8] = b"DRESTSST";
const FOOTER_LEN: usize = 44;
const TAG_VALUE: u8 = 0;
const TAG_TOMBSTONE: u8 = 1;

/// A value or a tombstone (`None`).
pub(crate) type Entry = Option<Vec<u8>>;

/// Encodes sorted entries as an SSTable.
pub(crate) fn build(entries: &BTreeMap<Vec<u8>, Entry>) -> Vec<u8> {
    let mut out = Vec::new();
    let mut index = Vec::new();
    let mut bloom = Bloom::with_capacity(entries.len());
    let mut block = Vec::new();
    let mut first_key: &[u8] = &[];

    for (key, entry) in entries {
        bloom.insert(key);
        if block.is_empty() {
            first_key = key;
        }
        let (tag, value) = match entry {
            Some(value) => (TAG_VALUE, value.as_slice()),
            None => (TAG_TOMBSTONE, &[][..]),
        };
        let key_len = u32::try_from(key.len()).expect("keys are shorter than 4 GiB");
        let value_len = u32::try_from(value.len()).expect("values are shorter than 4 GiB");
        block.extend_from_slice(&key_len.to_le_bytes());
        block.push(tag);
        block.extend_from_slice(&value_len.to_le_bytes());
        block.extend_from_slice(key);
        block.extend_from_slice(value);
        if block.len() >= BLOCK_SIZE {
            finish_block(&mut out, &mut index, &mut block, first_key);
        }
    }
    if !block.is_empty() {
        finish_block(&mut out, &mut index, &mut block, first_key);
    }

    let index_offset = out.len() as u64;
    let mut index_bytes = Vec::new();
    index_bytes.extend_from_slice(&(index.len() as u32).to_le_bytes());
    for handle in &index {
        put_sized(&mut index_bytes, &handle.first_key);
        index_bytes.extend_from_slice(&handle.offset.to_le_bytes());
        index_bytes.extend_from_slice(&handle.len.to_le_bytes());
    }
    out.extend_from_slice(&index_bytes);

    let bloom_offset = out.len() as u64;
    let mut bloom_bytes = Vec::new();
    bloom.encode(&mut bloom_bytes);
    out.extend_from_slice(&bloom_bytes);

    let mut footer = Vec::with_capacity(FOOTER_LEN);
    footer.extend_from_slice(&index_offset.to_le_bytes());
    footer.extend_from_slice(&(index_bytes.len() as u32).to_le_bytes());
    footer.extend_from_slice(&crc32fast::hash(&index_bytes).to_le_bytes());
    footer.extend_from_slice(&bloom_offset.to_le_bytes());
    footer.extend_from_slice(&(bloom_bytes.len() as u32).to_le_bytes());
    footer.extend_from_slice(&crc32fast::hash(&bloom_bytes).to_le_bytes());
    let footer_crc = crc32fast::hash(&footer);
    footer.extend_from_slice(&footer_crc.to_le_bytes());
    footer.extend_from_slice(MAGIC);
    out.extend_from_slice(&footer);
    out
}

fn finish_block(
    out: &mut Vec<u8>,
    index: &mut Vec<BlockHandle>,
    block: &mut Vec<u8>,
    first_key: &[u8],
) {
    index.push(BlockHandle {
        first_key: first_key.to_vec(),
        offset: out.len() as u64,
        len: u32::try_from(block.len()).expect("blocks are shorter than 4 GiB"),
    });
    out.extend_from_slice(block);
    out.extend_from_slice(&crc32fast::hash(block).to_le_bytes());
    block.clear();
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct BlockHandle {
    first_key: Vec<u8>,
    offset: u64,
    len: u32,
}

/// An open SSTable: its index and Bloom filter are kept in memory, its
/// blocks are read from the disk on demand.
#[derive(Debug)]
pub(crate) struct Table {
    name: String,
    index: Vec<BlockHandle>,
    bloom: Bloom,
}

impl Table {
    /// Opens an SSTable and checks every checksum in it, so that damage is
    /// found when the database starts rather than when a key is read.
    pub(crate) fn open<D: Disk + ?Sized>(disk: &mut D, name: &str) -> Result<Self, StorageError> {
        let data = disk.read(name)?;
        let corrupt = |what: &str| StorageError::corruption(format!("SSTable {name}: {what}"));

        let footer_start = data
            .len()
            .checked_sub(FOOTER_LEN)
            .ok_or_else(|| corrupt("too short for a footer"))?;
        let footer = &data[footer_start..];
        if &footer[FOOTER_LEN - 8..] != MAGIC {
            return Err(corrupt("wrong magic number"));
        }
        let mut reader = Reader::new(footer, "SSTable footer");
        let index_offset = reader.u64()?;
        let index_len = reader.u32()?;
        let index_crc = reader.u32()?;
        let bloom_offset = reader.u64()?;
        let bloom_len = reader.u32()?;
        let bloom_crc = reader.u32()?;
        let footer_crc = reader.u32()?;
        check_crc(&footer[..32], footer_crc, &format!("SSTable {name} footer"))?;

        let section = |offset: u64, len: usize| {
            let start = usize::try_from(offset).ok()?;
            let end = start.checked_add(len)?;
            (end <= footer_start).then(|| &data[start..end])
        };
        let index_bytes = section(index_offset, index_len as usize)
            .ok_or_else(|| corrupt("index out of range"))?;
        check_crc(index_bytes, index_crc, &format!("SSTable {name} index"))?;
        let bloom_bytes = section(bloom_offset, bloom_len as usize)
            .ok_or_else(|| corrupt("Bloom filter out of range"))?;
        check_crc(
            bloom_bytes,
            bloom_crc,
            &format!("SSTable {name} Bloom filter"),
        )?;
        let bloom = Bloom::decode(bloom_bytes)?;

        let mut reader = Reader::new(index_bytes, "SSTable index");
        let count = reader.u32()?;
        let mut index = Vec::new();
        let mut expected_offset = 0;
        let mut previous_key: Option<Vec<u8>> = None;
        for _ in 0..count {
            let handle = BlockHandle {
                first_key: reader.sized()?.to_vec(),
                offset: reader.u64()?,
                len: reader.u32()?,
            };
            if handle.offset != expected_offset {
                return Err(corrupt("blocks are not contiguous"));
            }
            let block = (handle.len as usize)
                .checked_add(4)
                .and_then(|len| section(handle.offset, len))
                .ok_or_else(|| corrupt("block out of range"))?;
            let (body, crc) = block.split_at(handle.len as usize);
            check_crc(
                body,
                u32::from_le_bytes(crc.try_into().expect("four bytes")),
                &format!("SSTable {name} block"),
            )?;
            let entries = decode_block(body)?;
            if entries.first().map(|(key, _)| key) != Some(&handle.first_key) {
                return Err(corrupt("index does not match its block"));
            }
            for (key, _) in entries {
                if previous_key
                    .as_ref()
                    .is_some_and(|previous| *previous >= key)
                {
                    return Err(corrupt("keys are not sorted"));
                }
                if !bloom.may_contain(&key) {
                    return Err(corrupt("Bloom filter misses a key"));
                }
                previous_key = Some(key);
            }
            expected_offset = handle.offset + u64::from(handle.len) + 4;
            index.push(handle);
        }
        reader.finish()?;
        if expected_offset != index_offset
            || bloom_offset != index_offset + u64::from(index_len)
            || bloom_offset + u64::from(bloom_len) != footer_start as u64
        {
            return Err(corrupt("sections do not fit together"));
        }

        Ok(Self {
            name: name.to_string(),
            index,
            bloom,
        })
    }

    /// Looks up a key: `None` if this table does not have it, otherwise its
    /// value or tombstone.
    pub(crate) fn get<D: Disk + ?Sized>(
        &self,
        disk: &mut D,
        key: &[u8],
    ) -> Result<Option<Entry>, StorageError> {
        if !self.bloom.may_contain(key) {
            return Ok(None);
        }
        let block = match self
            .index
            .partition_point(|handle| handle.first_key.as_slice() <= key)
        {
            0 => return Ok(None),
            after => &self.index[after - 1],
        };
        let len = (block.len as usize).checked_add(4).ok_or_else(|| {
            StorageError::corruption(format!("SSTable {} has a block too large", self.name))
        })?;
        let bytes = disk.read_at(&self.name, block.offset, len)?;
        let (body, crc) = bytes.split_at(block.len as usize);
        check_crc(
            body,
            u32::from_le_bytes(crc.try_into().expect("four bytes")),
            &format!("SSTable {} block", self.name),
        )?;
        Ok(decode_block(body)?
            .into_iter()
            .find(|(found, _)| found == key)
            .map(|(_, entry)| entry))
    }
}

impl Table {
    /// Reads every entry, in key order, checking each block's checksum.
    pub(crate) fn entries<D: Disk + ?Sized>(
        &self,
        disk: &mut D,
    ) -> Result<Vec<(Vec<u8>, Entry)>, StorageError> {
        let mut entries = Vec::new();
        for block in &self.index {
            let len = (block.len as usize).checked_add(4).ok_or_else(|| {
                StorageError::corruption(format!("SSTable {} has a block too large", self.name))
            })?;
            let bytes = disk.read_at(&self.name, block.offset, len)?;
            let (body, crc) = bytes.split_at(block.len as usize);
            check_crc(
                body,
                u32::from_le_bytes(crc.try_into().expect("four bytes")),
                &format!("SSTable {} block", self.name),
            )?;
            entries.extend(decode_block(body)?);
        }
        Ok(entries)
    }
}

fn decode_block(body: &[u8]) -> Result<Vec<(Vec<u8>, Entry)>, StorageError> {
    let mut reader = Reader::new(body, "SSTable block");
    let mut entries = Vec::new();
    while !reader.is_empty() {
        let key_len = reader.u32()? as usize;
        let tag = reader.u8()?;
        let value_len = reader.u32()? as usize;
        let key = reader.take(key_len)?.to_vec();
        let value = reader.take(value_len)?;
        let entry = match tag {
            TAG_VALUE => Some(value.to_vec()),
            TAG_TOMBSTONE if value.is_empty() => None,
            _ => return Err(StorageError::corruption("SSTable entry has an unknown tag")),
        };
        entries.push((key, entry));
    }
    if entries.is_empty() {
        return Err(StorageError::corruption("SSTable block is empty"));
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MemDisk;

    fn write(entries: &BTreeMap<Vec<u8>, Entry>) -> (MemDisk, Table) {
        let mut disk = MemDisk::new();
        disk.create("t.sst").unwrap();
        disk.append("t.sst", &build(entries)).unwrap();
        let table = Table::open(&mut disk, "t.sst").unwrap();
        (disk, table)
    }

    fn many() -> BTreeMap<Vec<u8>, Entry> {
        (0..2000u32)
            .map(|i| {
                let key = format!("key{i:05}").into_bytes();
                let entry = (i % 7 != 0).then(|| vec![(i % 251) as u8; (i % 40) as usize]);
                (key, entry)
            })
            .collect()
    }

    #[test]
    fn finds_every_entry_across_many_blocks() {
        let entries = many();
        let (mut disk, table) = write(&entries);
        assert!(table.index.len() > 5, "{} blocks", table.index.len());
        for (key, entry) in &entries {
            assert_eq!(table.get(&mut disk, key).unwrap(), Some(entry.clone()));
        }
    }

    #[test]
    fn entries_returns_everything_in_order() {
        let entries = many();
        let (mut disk, table) = write(&entries);
        let read: BTreeMap<_, _> = table.entries(&mut disk).unwrap().into_iter().collect();
        assert_eq!(read, entries);
    }

    #[test]
    fn misses_absent_keys() {
        let (mut disk, table) = write(&many());
        for key in [&b""[..], b"a", b"key", b"key00000x", b"key99999", b"zzz"] {
            assert_eq!(table.get(&mut disk, key).unwrap(), None, "{key:?}");
        }
    }

    #[test]
    fn holds_an_empty_table_and_large_values() {
        let (mut disk, table) = write(&BTreeMap::new());
        assert_eq!(table.get(&mut disk, b"x").unwrap(), None);
        let big: BTreeMap<_, _> = [(b"big".to_vec(), Some(vec![7; 1 << 20]))].into();
        let (mut disk, table) = write(&big);
        assert_eq!(
            table.get(&mut disk, b"big").unwrap(),
            Some(Some(vec![7; 1 << 20]))
        );
    }

    #[test]
    fn a_block_length_near_4_gib_is_an_error_not_a_panic() {
        // A crafted table: valid checksums, but the index claims a block of
        // almost 4 GiB.
        let entries: BTreeMap<_, _> = [(b"a".to_vec(), Some(b"1".to_vec()))].into();
        let mut bytes = build(&entries);
        let footer = bytes.len() - FOOTER_LEN;
        let index_offset =
            u64::from_le_bytes(bytes[footer..footer + 8].try_into().unwrap()) as usize;
        let index_len =
            u32::from_le_bytes(bytes[footer + 8..footer + 12].try_into().unwrap()) as usize;
        // count u32 | key length u32 | "a" | offset u64 | length u32
        let len_at = index_offset + 4 + 4 + 1 + 8;
        for huge in [u32::MAX, u32::MAX - 3, u32::MAX - 4] {
            bytes[len_at..len_at + 4].copy_from_slice(&huge.to_le_bytes());
            let index_crc = crc32fast::hash(&bytes[index_offset..index_offset + index_len]);
            bytes[footer + 12..footer + 16].copy_from_slice(&index_crc.to_le_bytes());
            let footer_crc = crc32fast::hash(&bytes[footer..footer + 32]);
            bytes[footer + 32..footer + 36].copy_from_slice(&footer_crc.to_le_bytes());
            let mut disk = MemDisk::new();
            disk.create("t.sst").unwrap();
            disk.append("t.sst", &bytes).unwrap();
            let error =
                Table::open(&mut disk, "t.sst").expect_err("a crafted length must be rejected");
            assert_eq!(
                error.kind(),
                std::io::ErrorKind::InvalidData,
                "length {huge}"
            );
        }
    }

    #[test]
    fn every_flipped_byte_is_detected_on_open() {
        let entries: BTreeMap<_, _> = (0..300u32)
            .map(|i| {
                (
                    i.to_be_bytes().to_vec(),
                    (i % 5 != 0).then(|| vec![i as u8; 20]),
                )
            })
            .collect();
        let bytes = build(&entries);
        for offset in 0..bytes.len() {
            let mut damaged = bytes.clone();
            damaged[offset] ^= 0xff;
            let mut disk = MemDisk::new();
            disk.create("t.sst").unwrap();
            disk.append("t.sst", &damaged).unwrap();
            let error = Table::open(&mut disk, "t.sst").expect_err("damage must be detected");
            assert_eq!(
                error.kind(),
                std::io::ErrorKind::InvalidData,
                "byte {offset}"
            );
        }
    }
}

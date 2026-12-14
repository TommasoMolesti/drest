//! A Bloom filter: a compact set that may answer "maybe" for a key it does
//! not contain, but never "no" for a key it does. SSTables keep one so that
//! most lookups of absent keys skip the file entirely.

use crate::StorageError;
use crate::bytes::Reader;

/// About 1% false positives with 10 bits per key and 7 hashes.
const BITS_PER_KEY: usize = 10;
const HASHES: u32 = 7;
const MIN_BITS: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Bloom {
    bits: Vec<u8>,
    hashes: u32,
}

impl Bloom {
    /// An empty filter sized for `keys` keys.
    pub(crate) fn with_capacity(keys: usize) -> Self {
        let bits = keys.saturating_mul(BITS_PER_KEY).max(MIN_BITS);
        Self {
            bits: vec![0; bits.div_ceil(8)],
            hashes: HASHES,
        }
    }

    pub(crate) fn insert(&mut self, key: &[u8]) {
        for bit in self.positions(key) {
            self.bits[bit / 8] |= 1 << (bit % 8);
        }
    }

    /// `false` means the key is certainly absent.
    pub(crate) fn may_contain(&self, key: &[u8]) -> bool {
        self.positions(key)
            .all(|bit| self.bits[bit / 8] & (1 << (bit % 8)) != 0)
    }

    /// Bit positions by double hashing: `h1 + i * h2`.
    fn positions(&self, key: &[u8]) -> impl Iterator<Item = usize> + use<> {
        let hash = hash(key);
        let h1 = hash & 0xffff_ffff;
        let h2 = (hash >> 32) | 1;
        let bits = (self.bits.len() * 8) as u64;
        (0..u64::from(self.hashes))
            .map(move |i| (h1.wrapping_add(i.wrapping_mul(h2)) % bits) as usize)
    }

    pub(crate) fn encode(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.hashes.to_le_bytes());
        out.extend_from_slice(&self.bits);
    }

    pub(crate) fn decode(bytes: &[u8]) -> Result<Self, StorageError> {
        let mut reader = Reader::new(bytes, "Bloom filter");
        let hashes = reader.u32()?;
        let bits = reader.take(bytes.len() - 4)?.to_vec();
        if !(1..=30).contains(&hashes) || bits.is_empty() {
            return Err(StorageError::corruption("Bloom filter is malformed"));
        }
        Ok(Self { bits, hashes })
    }
}

/// FNV-1a, then the SplitMix64 finalizer to spread the bits. Fixed and
/// portable, so a filter written on one machine reads the same on another.
fn hash(key: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &byte in key {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash ^= hash >> 30;
    hash = hash.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    hash ^= hash >> 27;
    hash = hash.wrapping_mul(0x94d0_49bb_1331_11eb);
    hash ^ (hash >> 31)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(i: u32) -> Vec<u8> {
        format!("key{i}").into_bytes()
    }

    #[test]
    fn never_misses_an_inserted_key() {
        let mut bloom = Bloom::with_capacity(1000);
        for i in 0..1000 {
            bloom.insert(&key(i));
        }
        assert!((0..1000).all(|i| bloom.may_contain(&key(i))));
    }

    #[test]
    fn false_positives_are_about_one_percent() {
        let mut bloom = Bloom::with_capacity(10_000);
        for i in 0..10_000 {
            bloom.insert(&key(i));
        }
        let false_positives = (10_000..20_000)
            .filter(|&i| bloom.may_contain(&key(i)))
            .count();
        assert!(
            false_positives < 200,
            "{false_positives} false positives in 10,000"
        );
    }

    #[test]
    fn round_trip() {
        let mut bloom = Bloom::with_capacity(3);
        bloom.insert(b"a");
        let mut encoded = Vec::new();
        bloom.encode(&mut encoded);
        assert_eq!(Bloom::decode(&encoded).unwrap(), bloom);
        assert!(Bloom::decode(&encoded[..4]).is_err());
    }
}

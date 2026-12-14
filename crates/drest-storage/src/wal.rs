//! The write-ahead log: every change is appended here and synced before the
//! write returns, so that it can be replayed after a crash.
//!
//! A record is a 12-byte header followed by a payload:
//!
//! ```text
//! payload length: u32 LE | payload CRC32: u32 LE | header CRC32: u32 LE
//! payload: tag u8 (1 = put, 2 = delete) | key length: u32 LE | key | value
//! ```
//!
//! The header has its own checksum, so a damaged length is detected instead
//! of being mistaken for the end of the log.

use crate::StorageError;

const HEADER_LEN: usize = 12;
const TAG_PUT: u8 = 1;
const TAG_DELETE: u8 = 2;

/// A change recorded in the log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Record {
    Put { key: Vec<u8>, value: Vec<u8> },
    Delete { key: Vec<u8> },
}

/// Encodes a put as one log record.
pub(crate) fn encode_put(key: &[u8], value: &[u8]) -> Vec<u8> {
    encode(TAG_PUT, key, value)
}

/// Encodes a delete as one log record.
pub(crate) fn encode_delete(key: &[u8]) -> Vec<u8> {
    encode(TAG_DELETE, key, &[])
}

fn encode(tag: u8, key: &[u8], value: &[u8]) -> Vec<u8> {
    let key_len = u32::try_from(key.len()).expect("keys are shorter than 4 GiB");
    let mut payload = Vec::with_capacity(5 + key.len() + value.len());
    payload.push(tag);
    payload.extend_from_slice(&key_len.to_le_bytes());
    payload.extend_from_slice(key);
    payload.extend_from_slice(value);

    let payload_len = u32::try_from(payload.len()).expect("records are shorter than 4 GiB");
    let mut record = Vec::with_capacity(HEADER_LEN + payload.len());
    record.extend_from_slice(&payload_len.to_le_bytes());
    record.extend_from_slice(&crc32fast::hash(&payload).to_le_bytes());
    let header_crc = crc32fast::hash(&record);
    record.extend_from_slice(&header_crc.to_le_bytes());
    record.extend_from_slice(&payload);
    record
}

/// The result of reading a log.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Replay {
    /// The records, in the order they were written.
    pub(crate) records: Vec<Record>,
    /// Length of the valid part of the log. Anything after it is the
    /// remainder of a write that never completed, and should be cut off.
    pub(crate) valid_len: usize,
}

/// Reads all records of a log.
///
/// An incomplete last record, a complete last record whose payload checksum
/// does not match, or a run of zero bytes up to the end of the log (which
/// some file systems leave after a power failure) is a write interrupted by
/// a crash: it was never acknowledged, so it is left out. Any other damage
/// is corruption and is reported as an error rather than guessed around.
pub(crate) fn replay(log: &[u8]) -> Result<Replay, StorageError> {
    let mut records = Vec::new();
    let mut pos = 0;
    while pos < log.len() {
        let Some(header) = log.get(pos..pos + HEADER_LEN) else {
            break;
        };
        let payload_len = u32_at(header, 0) as usize;
        let payload_crc = u32_at(header, 4);
        if crc32fast::hash(&header[..8]) != u32_at(header, 8) {
            if log[pos..].iter().all(|&byte| byte == 0) {
                break;
            }
            return Err(StorageError::corruption(format!(
                "log record header at byte {pos} has a wrong checksum"
            )));
        }
        let start = pos + HEADER_LEN;
        let Some(payload) = start
            .checked_add(payload_len)
            .and_then(|end| log.get(start..end))
        else {
            break;
        };
        let end = start + payload_len;
        if crc32fast::hash(payload) != payload_crc {
            if end == log.len() {
                break;
            }
            return Err(StorageError::corruption(format!(
                "log record at byte {pos} has a wrong checksum"
            )));
        }
        records.push(decode(payload).ok_or_else(|| {
            StorageError::corruption(format!("log record at byte {pos} cannot be decoded"))
        })?);
        pos = end;
    }
    Ok(Replay {
        records,
        valid_len: pos,
    })
}

fn decode(payload: &[u8]) -> Option<Record> {
    let (&tag, rest) = payload.split_first()?;
    let key_len = u32::from_le_bytes(rest.get(..4)?.try_into().ok()?) as usize;
    let key = rest.get(4..4usize.checked_add(key_len)?)?.to_vec();
    let value = &rest[4 + key_len..];
    match tag {
        TAG_PUT => Some(Record::Put {
            key,
            value: value.to_vec(),
        }),
        TAG_DELETE if value.is_empty() => Some(Record::Delete { key }),
        _ => None,
    }
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().expect("four bytes"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> (Vec<u8>, Vec<Record>) {
        let records = vec![
            Record::Put {
                key: b"a".to_vec(),
                value: b"1".to_vec(),
            },
            Record::Delete { key: b"a".to_vec() },
            Record::Put {
                key: vec![0, 255],
                value: vec![],
            },
        ];
        let mut log = Vec::new();
        for record in &records {
            log.extend(match record {
                Record::Put { key, value } => encode_put(key, value),
                Record::Delete { key } => encode_delete(key),
            });
        }
        (log, records)
    }

    #[test]
    fn round_trip() {
        let (log, records) = sample();
        let replay = replay(&log).unwrap();
        assert_eq!(replay.records, records);
        assert_eq!(replay.valid_len, log.len());
    }

    #[test]
    fn empty_log_has_no_records() {
        assert_eq!(
            replay(&[]).unwrap(),
            Replay {
                records: vec![],
                valid_len: 0
            }
        );
    }

    #[test]
    fn every_truncation_keeps_the_complete_records() {
        let (log, records) = sample();
        let ends: Vec<usize> = {
            let mut ends = vec![0];
            let mut pos = 0;
            for record in &records {
                pos += HEADER_LEN
                    + 5
                    + match record {
                        Record::Put { key, value } => key.len() + value.len(),
                        Record::Delete { key } => key.len(),
                    };
                ends.push(pos);
            }
            ends
        };
        for len in 0..=log.len() {
            let replay = replay(&log[..len]).unwrap();
            let complete = ends.iter().rposition(|&end| end <= len).unwrap();
            assert_eq!(replay.records, records[..complete], "length {len}");
            assert_eq!(replay.valid_len, ends[complete], "length {len}");
        }
    }

    #[test]
    fn a_zero_filled_tail_is_an_interrupted_write() {
        let (log, records) = sample();
        for zeros in [1, HEADER_LEN, 30] {
            let mut padded = log.clone();
            padded.resize(log.len() + zeros, 0);
            let replay = replay(&padded).unwrap();
            assert_eq!(replay.records, records, "{zeros} zero bytes");
            assert_eq!(replay.valid_len, log.len(), "{zeros} zero bytes");
        }
    }

    #[test]
    fn a_bad_header_followed_by_data_is_corruption() {
        let (log, _) = sample();
        let mut padded = log.clone();
        padded.extend_from_slice(&[0; HEADER_LEN]);
        padded.push(1);
        let error = replay(&padded).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
    }

    #[test]
    fn damage_before_the_last_record_is_corruption() {
        let (log, records) = sample();
        let last_start = log.len() - (HEADER_LEN + 5 + 2);
        assert!(matches!(records.last(), Some(Record::Put { .. })));
        for offset in 0..last_start {
            let mut damaged = log.clone();
            damaged[offset] ^= 0xff;
            let error = replay(&damaged).unwrap_err();
            assert_eq!(
                error.kind(),
                std::io::ErrorKind::InvalidData,
                "byte {offset}"
            );
        }
    }

    #[test]
    fn damage_in_the_last_record_never_returns_it_changed() {
        let (log, records) = sample();
        let last_start = log.len() - (HEADER_LEN + 5 + 2);
        for offset in last_start..log.len() {
            let mut damaged = log.clone();
            damaged[offset] ^= 0xff;
            if let Ok(replay) = replay(&damaged) {
                assert_eq!(replay.records, records[..2], "byte {offset}");
            }
        }
    }
}

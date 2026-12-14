//! Little helpers to decode the binary formats of the engine.

use crate::StorageError;

/// Reads fixed-size fields from a byte slice, failing with a corruption
/// error instead of panicking when the data is too short.
pub(crate) struct Reader<'a> {
    bytes: &'a [u8],
    what: &'a str,
}

impl<'a> Reader<'a> {
    /// `what` names the data in error messages.
    pub(crate) fn new(bytes: &'a [u8], what: &'a str) -> Self {
        Self { bytes, what }
    }

    pub(crate) fn take(&mut self, len: usize) -> Result<&'a [u8], StorageError> {
        if len > self.bytes.len() {
            return Err(StorageError::corruption(format!(
                "{} is truncated",
                self.what
            )));
        }
        let (head, tail) = self.bytes.split_at(len);
        self.bytes = tail;
        Ok(head)
    }

    pub(crate) fn u8(&mut self) -> Result<u8, StorageError> {
        Ok(self.take(1)?[0])
    }

    pub(crate) fn u32(&mut self) -> Result<u32, StorageError> {
        Ok(u32::from_le_bytes(
            self.take(4)?.try_into().expect("four bytes"),
        ))
    }

    pub(crate) fn u64(&mut self) -> Result<u64, StorageError> {
        Ok(u64::from_le_bytes(
            self.take(8)?.try_into().expect("eight bytes"),
        ))
    }

    /// A `u32` length followed by that many bytes.
    pub(crate) fn sized(&mut self) -> Result<&'a [u8], StorageError> {
        let len = self.u32()? as usize;
        self.take(len)
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }

    /// Fails unless every byte was consumed.
    pub(crate) fn finish(&self) -> Result<(), StorageError> {
        if self.is_empty() {
            Ok(())
        } else {
            Err(StorageError::corruption(format!(
                "{} has unexpected trailing bytes",
                self.what
            )))
        }
    }
}

/// Appends a `u32` length and the bytes.
pub(crate) fn put_sized(out: &mut Vec<u8>, bytes: &[u8]) {
    let len = u32::try_from(bytes.len()).expect("fields are shorter than 4 GiB");
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(bytes);
}

/// Checks the CRC32 stored after `data`.
pub(crate) fn check_crc(data: &[u8], crc: u32, what: &str) -> Result<(), StorageError> {
    if crc32fast::hash(data) == crc {
        Ok(())
    } else {
        Err(StorageError::corruption(format!(
            "{what} has a wrong checksum"
        )))
    }
}

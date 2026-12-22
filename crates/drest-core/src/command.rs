use std::fmt;

use drest_storage::StorageError;
use serde::{Deserialize, Serialize};

use crate::NodeId;

/// Longest key accepted, in bytes.
pub const MAX_KEY_LEN: usize = 1024;

/// Largest value accepted, in bytes (1 MiB).
pub const MAX_VALUE_LEN: usize = 1024 * 1024;

/// A request a client can make.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Command {
    /// Store `value` under `key`, replacing any previous value.
    Put { key: Vec<u8>, value: Vec<u8> },
    /// Read the value stored under `key`.
    Get { key: Vec<u8> },
    /// Remove `key`.
    Delete { key: Vec<u8> },
}

impl Command {
    /// The key the command is about.
    pub fn key(&self) -> &[u8] {
        match self {
            Command::Put { key, .. } | Command::Get { key } | Command::Delete { key } => key,
        }
    }

    /// Checks the key and value limits without touching any state.
    pub fn validate(&self) -> Result<(), Error> {
        let key = self.key();
        if key.is_empty() {
            return Err(Error::EmptyKey);
        }
        if key.len() > MAX_KEY_LEN {
            return Err(Error::KeyTooLong { len: key.len() });
        }
        if let Command::Put { value, .. } = self
            && value.len() > MAX_VALUE_LEN
        {
            return Err(Error::ValueTooLarge { len: value.len() });
        }
        Ok(())
    }
}

/// The answer to a successful [`Command`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Response {
    /// The `Put` was applied.
    Ok,
    /// The result of a `Get`: the value, or `None` if the key is absent.
    Value(Option<Vec<u8>>),
    /// The result of a `Delete`: whether the key existed.
    Deleted(bool),
}

/// Why a command was not applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The key has no bytes.
    EmptyKey,
    /// The key is longer than [`MAX_KEY_LEN`].
    KeyTooLong { len: usize },
    /// The value is larger than [`MAX_VALUE_LEN`].
    ValueTooLarge { len: usize },
    /// The storage engine failed.
    Storage(StorageError),
    /// The node is not the leader and did not apply the command. `leader`
    /// is the node it believes is the leader, if it knows one.
    NotLeader { leader: Option<NodeId> },
    /// The leader cannot change the cluster's members yet: an earlier
    /// change is not committed, or the leader is too new. Asking again
    /// later may work.
    Busy,
    /// The change of members is not allowed: it would leave too few or too
    /// many voters, it adds a node whose id is not new, or it removes a node
    /// that is not a member.
    ChangeRefused,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::EmptyKey => write!(f, "key is empty"),
            Error::KeyTooLong { len } => {
                write!(f, "key is {len} bytes, the limit is {MAX_KEY_LEN}")
            }
            Error::ValueTooLarge { len } => {
                write!(f, "value is {len} bytes, the limit is {MAX_VALUE_LEN}")
            }
            Error::Storage(error) => error.fmt(f),
            Error::NotLeader {
                leader: Some(leader),
            } => {
                write!(f, "not the leader; the leader is node {leader}")
            }
            Error::NotLeader { leader: None } => write!(f, "not the leader; no leader known"),
            Error::Busy => write!(f, "the leader cannot change the members yet; try again"),
            Error::ChangeRefused => write!(f, "this change of members is not allowed"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Storage(error) => Some(error),
            _ => None,
        }
    }
}

impl From<StorageError> for Error {
    fn from(error: StorageError) -> Self {
        Error::Storage(error)
    }
}

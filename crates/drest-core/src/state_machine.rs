use drest_storage::Storage;

use crate::{Command, Error, Response};

/// Applies commands, one at a time, to a storage engine.
///
/// The state machine is deterministic: the same sequence of commands always
/// produces the same responses and leaves the same contents. Raft relies on
/// this, since every node applies the same log.
#[derive(Debug, Default)]
pub struct StateMachine<S> {
    storage: S,
}

impl<S: Storage> StateMachine<S> {
    /// Creates a state machine over `storage`.
    pub fn new(storage: S) -> Self {
        Self { storage }
    }

    /// Applies `command` and returns its response.
    ///
    /// A command that breaks the key or value limits is rejected before it
    /// reaches the storage, so it changes nothing.
    pub fn apply(&mut self, command: Command) -> Result<Response, Error> {
        command.validate()?;
        let response = match command {
            Command::Put { key, value } => {
                self.storage.put(key, value)?;
                Response::Ok
            }
            Command::Get { key } => Response::Value(self.storage.get(&key)?),
            Command::Delete { key } => Response::Deleted(self.storage.delete(&key)?),
        };
        Ok(response)
    }

    /// The underlying storage.
    pub fn storage(&self) -> &S {
        &self.storage
    }
}

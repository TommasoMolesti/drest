//! Key-value state machine and types shared by all Drest crates.
//!
//! A [`Command`] is what clients ask for and what Raft will replicate from
//! milestone 4. A [`StateMachine`] applies commands one at a time to a
//! [`Storage`](drest_storage::Storage) and answers with a [`Response`].

mod command;
mod state_machine;

pub use command::{Command, Error, MAX_KEY_LEN, MAX_VALUE_LEN, Response};
pub use state_machine::StateMachine;

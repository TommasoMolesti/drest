//! Key-value state machine and types shared by all Drest crates.
//!
//! A [`Command`] is what clients ask for and what Raft will replicate from
//! milestone 4. A [`StateMachine`] applies commands one at a time to a
//! [`Storage`](drest_storage::Storage) and answers with a [`Response`].
//! Protocol code implements [`Node`] and talks to the world only through a
//! [`Context`], so the deterministic simulator can run it.

mod command;
mod node;
mod state_machine;

pub use command::{Command, Error, MAX_KEY_LEN, MAX_VALUE_LEN, Response};
pub use node::{
    Applied, ClientId, Configuration, ConfigurationEvent, Context, MembershipChange, Message, Node,
    NodeId, RequestId, Role, Session, Snapshot, SnapshotKind, TimerId,
};
pub use state_machine::StateMachine;

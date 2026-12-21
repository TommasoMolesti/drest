//! Naive replication: **wrong on purpose**, to show that the simulator finds
//! bugs. Do not use it as an example of how to replicate data. Raft
//! replaces it in milestone 4; it stays as a demo of a broken protocol.
//!
//! A node applies each client request to its own storage, answers the
//! client, and only then copies the write to the other nodes, once, with no
//! retry and no acknowledgement. If the node crashes, or the copy is lost,
//! after it confirmed a write, the other nodes never get that write, and a
//! client that moves to another node can read a value older than the one it
//! was told was stored: a lost write.
//!
//! It has no log, so it reports no role and no applied entry: the checks
//! that need them have nothing to look at, and the lost write stays the bug
//! the simulator finds.

use drest_core::{
    Command, Context, Message, Node, NodeId, RequestId, Session, StateMachine, TimerId,
};
use drest_storage::{Disk, LsmStorage, StorageError};

/// The only message: a write to apply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Replicate(pub Command);

impl Message for Replicate {
    fn name(&self) -> &'static str {
        "Replicate"
    }
}

/// A node of the naive replication protocol.
#[derive(Debug)]
pub struct NaiveNode<D: Disk> {
    machine: StateMachine<LsmStorage<D>>,
}

impl<D: Disk> NaiveNode<D> {
    /// Opens the node's storage on `disk`, creating it if the disk is
    /// empty.
    pub fn open(disk: D) -> Result<Self, StorageError> {
        Ok(Self {
            machine: StateMachine::new(LsmStorage::open(disk)?),
        })
    }
}

impl<D: Disk> Node for NaiveNode<D> {
    type Message = Replicate;

    fn on_start<C: Context<Replicate>>(&mut self, _ctx: &mut C) {}

    fn on_message<C: Context<Replicate>>(
        &mut self,
        _ctx: &mut C,
        _from: NodeId,
        message: Replicate,
    ) {
        // Nobody waits for the result of a copy.
        let _ = self.machine.apply(message.0);
    }

    fn on_timer<C: Context<Replicate>>(&mut self, _ctx: &mut C, _timer: TimerId) {}

    fn on_request<C: Context<Replicate>>(
        &mut self,
        ctx: &mut C,
        request: RequestId,
        _session: Session,
        command: Command,
    ) {
        // Sessions are ignored: a retry is applied again, one more bug.
        let write = !matches!(command, Command::Get { .. });
        let result = self.machine.apply(command.clone());
        let applied = result.is_ok();
        ctx.respond(request, result);
        if write && applied {
            let me = ctx.id();
            let others: Vec<NodeId> = ctx.nodes().iter().copied().filter(|&n| n != me).collect();
            for other in others {
                ctx.send(other, Replicate(command.clone()));
            }
        }
    }
}

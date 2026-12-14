//! The interface between protocol code and the world around it.
//!
//! A [`Node`] never does I/O, reads a clock or spawns work by itself: it
//! reacts to events and acts through a [`Context`]. The deterministic
//! simulator provides one context; a real network runtime can provide
//! another without changing protocol code.

use std::fmt::Debug;

use crate::{Command, Error, Response};

/// Identifies a node in the cluster. Ids start at 1.
pub type NodeId = u64;

/// Identifies one client request, as the node receives it.
pub type RequestId = u64;

/// Identifies a timer, chosen by the node that sets it.
pub type TimerId = u64;

/// A message nodes exchange.
pub trait Message: Clone + Debug {
    /// A short name for the kind of message, such as `"Replicate"`, shown in
    /// traces.
    fn name(&self) -> &'static str;
}

/// What a node can do while it handles an event.
pub trait Context<M: Message> {
    /// The id of the node handling the event.
    fn id(&self) -> NodeId;

    /// The ids of every node in the cluster, this one included, in order.
    fn nodes(&self) -> &[NodeId];

    /// The current time in milliseconds since the start of the run.
    fn now(&self) -> u64;

    /// Sends `message` to node `to`. The network may delay or lose it.
    fn send(&mut self, to: NodeId, message: M);

    /// Calls [`Node::on_timer`] with `timer` after `delay` milliseconds,
    /// unless the node crashes first.
    fn set_timer(&mut self, delay: u64, timer: TimerId);

    /// Answers the client request `request`. A node answers only requests
    /// it received, each at most once.
    fn respond(&mut self, request: RequestId, result: Result<Response, Error>);

    /// A random number. In the simulator it comes from the run's seed.
    fn random(&mut self) -> u64;
}

/// Protocol code: a state machine driven by events.
///
/// Storage is handed to a node when it is created, by whoever creates it;
/// the simulator gives each node its own simulated disk, which survives
/// crashes.
pub trait Node {
    /// The messages this protocol exchanges.
    type Message: Message;

    /// The node starts, for the first time or after a crash.
    fn on_start<C: Context<Self::Message>>(&mut self, ctx: &mut C);

    /// A message from node `from` arrives.
    fn on_message<C: Context<Self::Message>>(
        &mut self,
        ctx: &mut C,
        from: NodeId,
        message: Self::Message,
    );

    /// A timer set with [`Context::set_timer`] fires.
    fn on_timer<C: Context<Self::Message>>(&mut self, ctx: &mut C, timer: TimerId);

    /// A client asks for `command`. The node answers with
    /// [`Context::respond`], now or later, or never if it cannot.
    fn on_request<C: Context<Self::Message>>(
        &mut self,
        ctx: &mut C,
        request: RequestId,
        command: Command,
    );
}

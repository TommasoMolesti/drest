//! Writes runs in the trace format, version 4 (`docs/trace-format.md`).

use drest_core::NodeId;
use serde::Serialize;

/// Version of the trace format this simulator writes.
pub const TRACE_VERSION: u32 = 4;

/// One event of a trace, without its time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Event {
    /// The node starts for the first time.
    NodeStarted { node: NodeId },
    /// The node stops. With `power_loss`, its disk also loses what was not
    /// synced.
    NodeCrashed { node: NodeId, power_loss: bool },
    /// The node starts again after a crash, from what is on its disk.
    NodeRestarted { node: NodeId },
    /// The network splits: nodes in different groups cannot reach each
    /// other.
    NetworkPartitioned { groups: Vec<Vec<NodeId>> },
    /// Every node can reach every other node again.
    NetworkHealed,
    /// `node` sends message `id` to `to`.
    MessageSent {
        node: NodeId,
        id: u64,
        to: NodeId,
        #[serde(rename = "type")]
        name: String,
    },
    /// Message `id` arrives at `node`, its recipient.
    MessageDelivered { node: NodeId, id: u64 },
    /// The network loses message `id`; `node` is its recipient.
    MessageDropped { node: NodeId, id: u64 },
    /// Client `client` sends request `id` to `node`, for its operation
    /// number `seq`. A retry of an operation keeps its `seq`.
    ClientRequest {
        node: NodeId,
        id: u64,
        client: u64,
        seq: u64,
        op: &'static str,
        key: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        value: Option<String>,
    },
    /// `node` answers request `id`. `value` is present for `get` only;
    /// `leader` for an answer that says `node` is not the leader and names
    /// the node it believes is.
    ClientResponse {
        node: NodeId,
        id: u64,
        ok: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        value: Option<Option<String>>,
        #[serde(skip_serializing_if = "Option::is_none")]
        leader: Option<NodeId>,
    },
    /// `node` now has `role` in `term`.
    RoleChanged {
        node: NodeId,
        role: &'static str,
        term: u64,
    },
    /// `node` applied the log entry at `index`, created in `term`.
    EntryApplied { node: NodeId, index: u64, term: u64 },
    /// `node` saved a snapshot of its state up to the entry at `index`, of
    /// `term`, and cut its log there.
    SnapshotTaken { node: NodeId, index: u64, term: u64 },
    /// `node` replaced its state with the leader's snapshot up to the entry
    /// at `index`, of `term`.
    SnapshotInstalled { node: NodeId, index: u64, term: u64 },
    /// `node` starts to use another configuration, set by the entry at
    /// `index`.
    ConfigurationChanged {
        node: NodeId,
        index: u64,
        voters: Vec<NodeId>,
        learners: Vec<NodeId>,
    },
    /// The simulator stops `node`, removed from the cluster, and wipes its
    /// disk.
    NodeRemoved { node: NodeId },
    /// The checker found a problem.
    Violation { description: String },
}

#[derive(Serialize)]
struct Header<'a> {
    format: &'static str,
    version: u32,
    nodes: &'a [NodeId],
    seed: u64,
    protocol: &'a str,
}

#[derive(Serialize)]
struct Line<'a> {
    t: u64,
    #[serde(flatten)]
    event: &'a Event,
}

/// Builds a trace as JSON Lines text.
#[derive(Debug, Clone)]
pub struct TraceWriter {
    text: String,
}

impl TraceWriter {
    /// Starts a trace of `protocol` with its header line.
    pub fn new(nodes: &[NodeId], seed: u64, protocol: &str) -> Self {
        let mut writer = Self {
            text: String::new(),
        };
        writer.line(&Header {
            format: "drest-trace",
            version: TRACE_VERSION,
            nodes,
            seed,
            protocol,
        });
        writer
    }

    /// Appends `event`, which happened at time `t`.
    pub fn push(&mut self, t: u64, event: &Event) {
        self.line(&Line { t, event });
    }

    /// The trace so far.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The finished trace.
    pub fn into_text(self) -> String {
        self.text
    }

    fn line(&mut self, value: &impl Serialize) {
        let json = serde_json::to_string(value).expect("trace events always serialize");
        self.text.push_str(&json);
        self.text.push('\n');
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_follow_the_trace_format() {
        let mut trace = TraceWriter::new(&[1, 2], 42, "naive");
        trace.push(0, &Event::NodeStarted { node: 1 });
        trace.push(
            3,
            &Event::MessageSent {
                node: 1,
                id: 1,
                to: 2,
                name: "Replicate".into(),
            },
        );
        trace.push(
            4,
            &Event::ClientRequest {
                node: 1,
                id: 1,
                client: 3,
                seq: 7,
                op: "put",
                key: "k\"1".into(),
                value: Some("v".into()),
            },
        );
        trace.push(
            5,
            &Event::ClientResponse {
                node: 1,
                id: 2,
                ok: true,
                value: Some(None),
                leader: None,
            },
        );
        trace.push(
            5,
            &Event::ClientResponse {
                node: 2,
                id: 3,
                ok: false,
                value: None,
                leader: Some(1),
            },
        );
        trace.push(
            5,
            &Event::RoleChanged {
                node: 1,
                role: "leader",
                term: 2,
            },
        );
        trace.push(
            5,
            &Event::EntryApplied {
                node: 1,
                index: 4,
                term: 2,
            },
        );
        trace.push(
            5,
            &Event::SnapshotTaken {
                node: 1,
                index: 100,
                term: 2,
            },
        );
        trace.push(
            5,
            &Event::SnapshotInstalled {
                node: 2,
                index: 100,
                term: 2,
            },
        );
        trace.push(
            5,
            &Event::ConfigurationChanged {
                node: 1,
                index: 7,
                voters: vec![1, 2, 3],
                learners: vec![4],
            },
        );
        trace.push(6, &Event::NodeRemoved { node: 2 });
        trace.push(
            6,
            &Event::Violation {
                description: "lost write".into(),
            },
        );
        assert_eq!(
            trace.into_text(),
            concat!(
                r#"{"format":"drest-trace","version":4,"nodes":[1,2],"seed":42,"protocol":"naive"}"#,
                "\n",
                r#"{"t":0,"kind":"node_started","node":1}"#,
                "\n",
                r#"{"t":3,"kind":"message_sent","node":1,"id":1,"to":2,"type":"Replicate"}"#,
                "\n",
                r#"{"t":4,"kind":"client_request","node":1,"id":1,"client":3,"seq":7,"op":"put","key":"k\"1","value":"v"}"#,
                "\n",
                r#"{"t":5,"kind":"client_response","node":1,"id":2,"ok":true,"value":null}"#,
                "\n",
                r#"{"t":5,"kind":"client_response","node":2,"id":3,"ok":false,"leader":1}"#,
                "\n",
                r#"{"t":5,"kind":"role_changed","node":1,"role":"leader","term":2}"#,
                "\n",
                r#"{"t":5,"kind":"entry_applied","node":1,"index":4,"term":2}"#,
                "\n",
                r#"{"t":5,"kind":"snapshot_taken","node":1,"index":100,"term":2}"#,
                "\n",
                r#"{"t":5,"kind":"snapshot_installed","node":2,"index":100,"term":2}"#,
                "\n",
                r#"{"t":5,"kind":"configuration_changed","node":1,"index":7,"voters":[1,2,3],"learners":[4]}"#,
                "\n",
                r#"{"t":6,"kind":"node_removed","node":2}"#,
                "\n",
                r#"{"t":6,"kind":"violation","description":"lost write"}"#,
                "\n",
            )
        );
    }
}

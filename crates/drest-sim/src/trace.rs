//! Writes runs in the trace format, version 1 (`docs/trace-format.md`).

use drest_core::NodeId;
use serde::Serialize;

/// Version of the trace format this simulator writes.
pub const TRACE_VERSION: u32 = 1;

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
    /// A client sends request `id` to `node`.
    ClientRequest {
        node: NodeId,
        id: u64,
        op: &'static str,
        key: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        value: Option<String>,
    },
    /// `node` answers request `id`. `value` is present for `get` only.
    ClientResponse {
        node: NodeId,
        id: u64,
        ok: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        value: Option<Option<String>>,
    },
    /// The checker found a problem.
    Violation { description: String },
}

#[derive(Serialize)]
struct Header<'a> {
    format: &'static str,
    version: u32,
    nodes: &'a [NodeId],
    seed: u64,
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
    /// Starts a trace with its header line.
    pub fn new(nodes: &[NodeId], seed: u64) -> Self {
        let mut writer = Self {
            text: String::new(),
        };
        writer.line(&Header {
            format: "drest-trace",
            version: TRACE_VERSION,
            nodes,
            seed,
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
        let mut trace = TraceWriter::new(&[1, 2], 42);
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
            },
        );
        trace.push(
            6,
            &Event::Violation {
                description: "lost write".into(),
            },
        );
        assert_eq!(
            trace.into_text(),
            concat!(
                r#"{"format":"drest-trace","version":1,"nodes":[1,2],"seed":42}"#,
                "\n",
                r#"{"t":0,"kind":"node_started","node":1}"#,
                "\n",
                r#"{"t":3,"kind":"message_sent","node":1,"id":1,"to":2,"type":"Replicate"}"#,
                "\n",
                r#"{"t":4,"kind":"client_request","node":1,"id":1,"op":"put","key":"k\"1","value":"v"}"#,
                "\n",
                r#"{"t":5,"kind":"client_response","node":1,"id":2,"ok":true,"value":null}"#,
                "\n",
                r#"{"t":6,"kind":"violation","description":"lost write"}"#,
                "\n",
            )
        );
    }
}

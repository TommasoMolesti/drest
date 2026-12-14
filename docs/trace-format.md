# Trace format

**Version:** 1

A trace records one simulation run, event by event. The simulator writes it; the visualizer and humans read it. Encoding decided in [ADR 11](adr/0011-encode-traces-as-json-lines.md).

## File

- JSON Lines: UTF-8, one JSON object per line, lines separated by `\n`, extension `.jsonl`.
- The first line is the **header**. Every following line is an **event**.
- A message with no `message_delivered` or `message_dropped` was still in flight when the trace ended.
- Events appear in the order they happened. Events with the same time keep the order in which the simulator processed them.

## Header

```json
{"format":"drest-trace","version":1,"nodes":[1,2,3],"seed":42}
```

| Field | Type | Meaning |
| --- | --- | --- |
| `format` | string | Always `"drest-trace"`. |
| `version` | integer | Version of this specification. Readers reject versions they do not know. |
| `nodes` | array of integers | Ids of the nodes in the cluster, in display order. |
| `seed` | integer or `null` | Seed of the simulation run, from 0 to 2^53 − 1 so that JavaScript reads it exactly; `null` for hand-written traces. |

## Events

Every event has these fields:

| Field | Type | Meaning |
| --- | --- | --- |
| `t` | integer | Simulated time in milliseconds since the start of the run. Never decreases. |
| `kind` | string | One of the kinds below. |
| `node` | integer | The node where the event happens. Absent for events that belong to the whole cluster, marked *(cluster)* below. |

Additional fields depend on the kind. Readers ignore kinds they do not know.

### Node lifecycle

| Kind | Extra fields | Meaning |
| --- | --- | --- |
| `node_started` | none | The node starts for the first time. |
| `node_crashed` | `power_loss` (boolean, optional, default `false`) | The node stops; in-flight messages to it are lost. With `power_loss`, its disk also loses what was not synced. |
| `node_restarted` | none | The node starts again after a crash, with what it had persisted on disk. |

### Messages

| Kind | Extra fields | Meaning |
| --- | --- | --- |
| `message_sent` | `id` (integer, unique among messages), `to` (node id), `type` (string, for example `"RequestVote"`) | `node` sends a message to `to`. |
| `message_delivered` | `id` | The message arrives at `node`, its recipient. |
| `message_dropped` | `id` | The network loses the message; `node` is its recipient. |

### Network

| Kind | Extra fields | Meaning |
| --- | --- | --- |
| `network_partitioned` *(cluster)* | `groups` (array of arrays of node ids) | The network splits: nodes in different groups cannot reach each other. |
| `network_healed` *(cluster)* | none | Every node can reach every other node again. |

### Role

| Kind | Extra fields | Meaning |
| --- | --- | --- |
| `role_changed` | `role` (`"follower"`, `"candidate"` or `"leader"`), `term` (integer) | `node` changes Raft role or term. |

### Clients

| Kind | Extra fields | Meaning |
| --- | --- | --- |
| `client_request` | `id` (integer, unique among client requests; counted separately from message ids), `op` (`"put"`, `"get"` or `"delete"`), `key` (string), `value` (string, only for `put`) | A client sends a request to `node`. |
| `client_response` | `id` (the request id), `ok` (boolean), `value` (string or `null`, only for `get`) | `node` answers the request. |

### Checker

| Kind | Extra fields | Meaning |
| --- | --- | --- |
| `violation` *(cluster)* | `description` (string) | The simulator's checker found a problem, such as a lost write, which became visible at this time. |

## Example

```json
{"format":"drest-trace","version":1,"nodes":[1,2,3],"seed":null}
{"t":0,"kind":"node_started","node":1}
{"t":150,"kind":"role_changed","node":1,"role":"candidate","term":1}
{"t":150,"kind":"message_sent","node":1,"id":1,"to":2,"type":"RequestVote"}
{"t":162,"kind":"message_delivered","node":2,"id":1}
```

A complete hand-written example, an election followed by a leader crash, is in `web/public/traces/election.jsonl`.

## Versioning

- Adding an optional field or a new event kind that readers may ignore does not change the version.
- Removing or renaming a field, changing a meaning or adding a required field increases `version` by one and is recorded in this document.

### History

- **Version 1** (milestone 3): `node` becomes optional, for cluster events; new kinds `network_partitioned`, `network_healed` and `violation`; `node_crashed` gets `power_loss`; seeds are limited to 2^53 − 1.
- **Version 0** (milestone 0): first version.

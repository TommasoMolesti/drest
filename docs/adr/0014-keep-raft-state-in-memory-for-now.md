# 14. Keep the Raft state machine in memory for now

Date: 2026-12-22

## Status

Accepted

## Context

Drest has a storage engine on disk (ADR 13) and a replicated cluster (ADR 12), but the two are not connected: a Raft node keeps its keys and values in memory. What it needs after a crash is on disk in another form, a log and a snapshot. The milestone 5a spec leaves the connection out of scope, without giving a reason.

Options:

- **keep the state machine in memory:** simple, and safe thanks to the log and the snapshot;
- **keep it in the LSM-tree:** allows more data than fits in memory, but the engine's own log would repeat the work of the Raft log, and snapshots and recovery would have to be designed again.

## Decision

For now, Raft nodes keep their state machine in memory. This is a temporary choice, made for simplicity. Connecting Raft to the LSM-tree is an idea in the [roadmap](../roadmap.md), with no date.

## Consequences

- The data of a cluster must fit in the memory of each node.
- Every snapshot writes all the data again.
- The LSM-tree is used by the single node and by naive replication, not by Raft. Documents must not suggest otherwise.

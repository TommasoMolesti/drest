# Milestone 4: Raft, basic

**Status:** done on 2026-12-21.

## Goal

Replace the naive replication of milestone 3 with **Raft**: the nodes elect a leader, the leader puts every client command in a replicated log, and a command is applied and confirmed only once a majority of the nodes has stored it. The simulator of milestone 3, which finds lost writes in most seeds with naive replication, must find **none** with Raft, on 3 and on 5 nodes, under the same faults.

The demo: in the visualizer, run Raft on a seed, watch the leader crash and a new one get elected, and see that no write is lost; switch to naive replication and the simulator finds a bug again.

## Design

```text
client ──request (client id, seq)──▶ follower ──"not leader, try N"──▶ client
client ──request (client id, seq)──▶ leader
                                       │ append to its log (synced)
                                       ▼
                               AppendEntries ──▶ followers (append, sync, ack)
                                       │ majority acked: committed
                                       ▼
                     every node applies committed entries in log order
                     to its state machine; the leader answers the client
```

Raft follows the extended paper by Ongaro and Ousterhout, "In Search of an Understandable Consensus Algorithm", with client sessions from section 6.3 of Ongaro's thesis. It lives in `drest-raft` and implements the `Node` interface of milestone 3.

### Roles and elections

- Every node is a **follower**, a **candidate** or the **leader**, in a numbered **term**.
- A follower that hears nothing from a leader for an **election timeout**, chosen at random between 150 and 300 ms from the node's random numbers, becomes a candidate: it starts a new term, votes for itself and asks the others for their vote.
- A node grants at most one vote per term, and only to a candidate whose log is at least as up to date as its own (last term, then last index).
- A candidate that gets the votes of a majority becomes the leader and sends heartbeats (empty `AppendEntries`) every 50 ms.
- Any node that sees a higher term steps down to follower in that term.
- Every change of role or term appears in the trace as `role_changed`, which the visualizer already draws.

### Log replication

- The leader appends each client command to its log, with its term and index, and sends the new entries to every follower with `AppendEntries`, together with the index and term of the entry before them.
- A follower accepts the entries only if its log has that previous entry; otherwise it refuses, and the leader retries with earlier entries until the logs match. Conflicting entries of the follower are removed.
- An entry is **committed** when the leader has stored it on a majority of nodes and it belongs to the leader's current term (entries of older terms are committed with it, as the paper says).
- Every node applies committed entries in log order, each exactly once. The leader answers the client after it applies the entry.

### Durability

> Extended in [milestone 5a](m5a-linearizable-reads-and-snapshots.md#snapshots): a restarted node starts from its last snapshot.

- Every node keeps its current term, its vote and its log on its own simulated disk, in an append-only file with a length and a checksum per record, as the write-ahead log of milestone 2 does.
- A node syncs these to disk **before** it sends anything that depends on them: a vote, an acknowledgement of entries, or the leader's own count of its copy. A power loss can therefore never make a node forget a vote or an entry it has acknowledged.
- The commit index and the state machine are not saved: after a restart, the node learns the commit index from the leader and rebuilds its state machine by applying the committed log from the start. Snapshots, which let the log be cut and the state machine be kept on disk, come in milestone 5.

### Client sessions (issue #19)

- Every client request carries a **client id** and a **sequence number** that grows by one for each new operation of that client. A retry of the same operation, to the same or another node, keeps the same sequence number.
- The `Node` interface passes them to `on_request`; the simulated clients fill them in.
- The state machine remembers, for each client, the last sequence number it applied and its answer. A committed entry with a sequence number already applied is not applied again: the node answers with the remembered result. So an operation is applied at most once, however many times the client retries.
- Sessions never expire in this milestone: the simulated clients are few and the runs short.

### Reads

> Replaced in [milestone 5a](m5a-linearizable-reads-and-snapshots.md#reads-readindex-thesis-section-64): reads no longer go through the log.

- A `get` goes through the log like a write: it is committed and applied in order, and answered from the state machine at that point. This is slow but always correct, even when an old leader is cut off from the others. Faster reads that skip the log come in milestone 5.

### Finding the leader

- A node that is not the leader answers a client request with a new error, **not leader**, with the id of the leader it knows, if any.
- The simulated client then sends the same request to that node, or to the next node in turn if there is no hint; it still moves on after its timeout.

### Naive replication

- Naive replication stays in `drest-sim` as a demo of a broken protocol. The simulator, the command line and the visualizer choose the protocol: `raft` by default, or `naive`.
- It gets the new request fields but keeps its bug: it must still lose writes, so the milestone 3 oracle keeps running against it.
- It has no log, so it reports no role and no applied entry: the checks below that need them have nothing to look at, and the lost write stays the bug the simulator finds. (Decided by the maintainer on 2026-12-21, in the review of pull request #25.)

### Simulator checks

Besides the lost-write checker of milestone 3, the simulator checks, while it runs:

- **Election safety:** at most one node becomes leader in each term.
- **State machine safety:** no two nodes apply different commands at the same log index. Each node reports every entry it applies through the context, with its index, term and command.
- **At most once:** no node applies the same (client id, sequence number) twice while its state machine lives. A node that restarts rebuilds its state machine by applying its log again, so its count starts again. (Added on 2026-12-21, in the review of pull request #25.)

A failed check is a violation, reported like a lost write, with its time and a description.

### Traces

The [trace format](../trace-format.md) goes to **version 2**:

- `client_request` gets `client` and `seq`;
- `client_response` gets an optional `leader`, the hint of a `not leader` answer;
- new kind `entry_applied` with `index` and `term`: `node` applied that log entry;
- the header gets `protocol` (`"raft"` or `"naive"`).

The visualizer reads version 2 and the existing example traces are migrated.

### Visualizer

- A choice between **Raft** and **Naive** next to the seed field.
- Nodes show their role and term with the colours that already exist, and their last applied index.
- **Find a bug** works with both protocols: with Raft it is expected to find nothing in the first 1,000 seeds, and says so.

## Oracle

The maintainer owns these; agents may not weaken them.

1. **No lost writes with Raft:** with default settings and faults, the checker reports no violation of any kind for any seed from 0 to 999, on 3 nodes and on 5 nodes.
2. **The checks still bite:** with naive replication on 3 nodes, the checker still reports a lost write for at least one seed from 0 to 999 (milestone 3, oracle 2). Each new check (election safety, state machine safety, at most once) has unit tests with a hand-written history or trace that breaks it and one that does not.
3. **Retries are safe:** with Raft and a client timeout shorter than a commit (20 ms), the checker reports no violation for any seed from 0 to 999 on 3 nodes, and clients do retry operations that were later committed in at least 100 runs.
4. **The cluster makes progress:** with faults off, every client operation is answered, on 3 and 5 nodes, for every seed from 0 to 199, and the first leader is elected within 1 second. With default faults, at least half of all client operations in seeds 0 to 999 are answered. (The maintainer sets this threshold again after the first measurement.) A cluster that never answers would lose nothing; this oracle stops that from passing.
5. **The faults hit the leader:** across seeds 0 to 999 with default settings, the node that is leader at that moment crashes or loses power at least 100 times, and is cut off from the majority by a partition at least 100 times.
6. **Determinism:** milestone 3, oracle 1, still holds. A reference trace of Raft on seed 42 is added; native and WebAssembly builds produce it exactly.

## Known limits

- All nodes share one perfect clock, and messages are never duplicated (milestone 3 limits).
- The log grows without limit; a restarted node replays it all.
- The cluster's members are fixed for a run.

## Out of scope

Snapshots and log compaction, membership changes, reads that skip the log, a full linearizability checker (all milestone 5); pre-vote, leadership transfer, session expiry, message duplication, clock drift, a real network runtime.

## Plan

Three pull requests, each working on its own:

1. **Sessions and checks:** client id and sequence number in the `Node` interface and the simulated clients, the `not leader` error and the client following the hint, reporting applied entries through the context, the three new checks with their unit tests, the protocol choice, trace version 2. Naive replication is adapted. Closes issue #19 together with part 2.
2. **Raft:** elections, log replication, durability and sessions in `drest-raft`, run by the simulator with `--protocol raft`. Oracles 1, 3, 4, 5 and the native part of 6.
3. **Browser:** the protocol choice, roles, terms and applied index in the visualizer, the WebAssembly part of oracle 6.

## Done when

- [x] The oracle above is implemented and passes in CI.
- [x] The demo works by hand: in the visualizer, a Raft run shows a leader crash followed by a new election with no violation, and switching to naive replication lets **Find a bug** find a lost write again.
- [x] The issues for this milestone, issue #19 included, are closed by pull requests that went through the review flow.

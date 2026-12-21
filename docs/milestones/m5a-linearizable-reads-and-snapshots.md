# Milestone 5a: linearizability, snapshots and fast reads

**Status:** approved on 2026-12-21.

Milestone 5 of the roadmap is split in two (decided by the maintainer on 2026-12-21): **5a**, this one, and **5b**, membership changes, which gets its own spec once 5a is done.

## Goal

Three things, in this order:

1. **A stricter referee.** The simulator gets a **linearizability checker**: for every run, it decides whether some order of the client operations exists that respects real time and gives every answer the clients saw. It replaces "no lost write" as the main safety check, and it comes first, before any Raft code changes, as the simulator came before Raft.
2. **Snapshots.** A node saves its state machine to disk every 100 applied entries and cuts its log there, so logs stop growing without limit. A follower too far behind gets the leader's snapshot instead of the entries it lacks.
3. **Fast reads.** A `get` no longer goes through the log: the leader answers it after confirming, with one round of heartbeats, that it is still the leader (ReadIndex).

The demo: in the visualizer, a run with crashes shows nodes taking snapshots and a restarted node catching up from the leader's snapshot, and reads are answered without new log entries. That the checker catches stale reads is shown by oracle 3, in the tests, not in the visualizer. (Corrected by the maintainer on 2026-12-21: the read option that skips ReadIndex stays hidden.)

## Design

### Linearizability checker

- A history is **linearizable** if every operation can be placed at one instant between the moment its client sent it and the moment the client got the answer, so that the answers are those of a single key-value map applying the operations one at a time in that order (Herlihy and Wing, 1990).
- Every operation touches one key, and linearizability holds for the whole store exactly when it holds for each key on its own. The checker therefore checks each key separately.
- It uses the algorithm of Wing and Gong, with the state cache of Lowe ("WGL", as in the Knossos and Porcupine checkers): a depth-first search over the operations that could come next, which remembers which (set of placed operations, value) pairs it has already tried.
- An operation that never got an answer, or got an error after it may have reached a leader, may or may not have taken effect: the checker may place it at any instant after it was sent, or leave it out.
- It runs on the whole history at the end of a run. A violation names the key and the shortest stretch of operations the checker could not order, with their times.
- The lost-write check of milestone 3 stays: it is cheap, it runs while the history grows, and its message is easier to read.

### Snapshots

- After applying an entry whose index is a multiple of 100, a node takes a **snapshot**: the state machine's keys and values, the client sessions table, and the index and term of that last entry.
- The snapshot goes to a new file, which is synced and then renamed over the previous snapshot, with the directory synced after. Then the log is rewritten without the entries the snapshot covers, the same way: new file, sync, rename, directory sync. A power loss at any point leaves either the old snapshot and log, or the new ones, never a mix that loses a committed entry.
- On restart a node loads its snapshot, if any, then applies the committed log entries after it.
- When the leader needs to send a follower an entry that it has already cut from its log, it sends its snapshot instead, whole, in one `InstallSnapshot` message. The follower saves it the same way, keeps any log entries after it that match, and drops the rest.
- Snapshots are taken by every node on its own; nothing about them goes through the log.

### Reads (ReadIndex, thesis section 6.4)

- A leader answers a `get` only after it has committed an entry of its own term (the empty entry it appends when elected).
- It notes its commit index as the **read index**, sends a round of heartbeats, and waits for a majority to answer in its current term. That proves no other leader had been elected when the read arrived.
- It then waits until it has applied up to the read index and answers from its state machine. The read does not touch the log.
- Followers still answer reads with **not leader**; reads from followers are out of scope.
- For the oracle only, Raft gets a test option that answers reads at once from the leader's state machine, without the heartbeat round. It is wrong on purpose: a leader cut off from the majority serves old values. It is never the default and cannot be chosen from the command line or the visualizer.

### Traces

The [trace format](../trace-format.md) goes to **version 3**: new kinds `snapshot_taken` and `snapshot_installed`, each with `node`, `index` and `term`. The visualizer shows each node's snapshot index next to its applied index, and lists the new events.

## Oracle

The maintainer owns these; agents may not weaken them.

1. **Raft is linearizable:** with default settings and faults, the linearizability checker reports no violation for any seed from 0 to 999, on 3 and on 5 nodes, and also with a client timeout of 20 ms on 3 nodes.
2. **The checker is right:**
   - unit tests with hand-written histories: linearizable ones, including overlapping writes and operations that never got an answer, and non-linearizable ones, including a stale read and a read of a value never written;
   - with naive replication on 3 nodes, every seed from 0 to 999 in which the lost-write check fires is also not linearizable;
   - it checks every seed from 0 to 999 of oracle 1 within the time CI already allows for the simulation tests.
3. **Stale reads are caught:** with the test option that skips the heartbeat round, the checker finds a violation in at least one seed from 0 to 999 on 3 nodes.
4. **Snapshots happen and are used:** across seeds 0 to 999 with default settings, nodes take snapshots, a follower installs a snapshot sent by the leader in at least 100 runs, and a node restarts from a snapshot in at least 100 runs. With faults off, no node ever holds more than 300 entries in its log.
5. **Snapshots survive power loss:** a test cuts power at every disk operation of taking a snapshot, cutting the log and installing a snapshot; reopening always gives either the state before or the state after, and never loses a committed entry.
6. **Reads skip the log:** with faults off, no applied log entry carries a `get`.
7. **Earlier oracles still hold:** oracles 1 to 5 of milestone 4, unchanged.
8. **Determinism:** the Raft reference trace for seed 42 is regenerated for trace version 3 and reproduced natively and in WebAssembly.

## Known limits

- The snapshot travels in one message, whatever its size.
- Sessions still never expire, and the sessions table goes into every snapshot.
- The cluster's members are fixed for a run (milestone 5b).

## Out of scope

Membership changes (milestone 5b); reads from followers; leader leases; chunked snapshot transfer; keeping the state machine in the LSM-tree of milestone 2; pre-vote; leadership transfer; session expiry.

## Plan

Four pull requests, each working on its own:

1. **Checker:** the linearizability checker with its unit tests, run by the simulator on every run. Oracle 2, and oracle 1 against today's Raft, whose reads still go through the log.
2. **Snapshots:** taking, saving, cutting the log, `InstallSnapshot`, restart from a snapshot, trace version 3. Oracles 4 and 5.
3. **ReadIndex:** fast reads and the test option that skips the heartbeat round. Oracles 3 and 6; oracle 1 again.
4. **Browser:** snapshot index and the new events in the visualizer, the WebAssembly part of oracle 8.

## Done when

- [ ] The oracle above is implemented and passes in CI.
- [ ] The demo works by hand in the visualizer.
- [ ] The issues for this milestone are closed by pull requests that went through the review flow.

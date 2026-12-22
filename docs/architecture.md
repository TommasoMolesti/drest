# Architecture

How Drest works **today**, after milestone 5. To learn it step by step instead, with experiments, take the [guided tour](guide/README.md). No knowledge of Raft or LSM-trees is needed: terms are explained as they appear, and again in the [glossary](#glossary).

The [milestone specs](milestones/) say what each step set out to build and are kept as they were approved, so a later one can replace part of an earlier one. The [ADRs](adr/) say why. This document describes the result; update it in the same pull request as any change that makes it wrong.

## What exists and what does not

Drest is a key-value store with three operations: `put`, `get` and `delete`. Keys are 1 to 1,024 bytes, values up to 1 MiB. It runs in two forms:

| | Single node | Cluster |
| --- | --- | --- |
| How to run it | `drest`, a command-line client with the store inside its own process | `drest-sim`, or the web visualizer |
| Where it runs | On a real computer, with real files | **Only inside the simulator**: network, clock, disks and clients are simulated |
| Replication | None | Raft, on 3 nodes by default |
| Where the data lives | In memory, or in an LSM-tree with `--data-dir` | In memory on every node, rebuilt after a crash from a snapshot and a log on disk |

Two consequences are easy to miss:

- **There is no network server yet.** The protocol code is written so that a real network can replace the simulated one, but nobody has built that part.
- **Raft nodes do not use the LSM-tree.** The two storage paths are separate ([ADR 14](adr/0014-keep-raft-state-in-memory-for-now.md)).

## The crates

```mermaid
graph BT
  core[drest-core] --> storage[drest-storage]
  raft[drest-raft] --> core
  raft --> storage
  cli[drest-cli] --> core
  cli --> storage
  sim[drest-sim] --> raft
  sim --> core
  sim --> storage
  wasm[drest-wasm] --> sim
  web[web/] --> wasm
```

An arrow means "depends on".

| Crate | What it holds | Start reading at |
| --- | --- | --- |
| `drest-storage` | The `Storage` and `Disk` interfaces, the in-memory store, the LSM-tree | `src/lsm.rs` |
| `drest-core` | Commands and responses, the state machine, the `Node` and `Context` interfaces | `src/node.rs` |
| `drest-raft` | The Raft protocol and what a Raft node keeps on disk | `src/lib.rs`, `src/log.rs` |
| `drest-sim` | The simulator, its checks, naive replication, the `drest-sim` command | `src/sim.rs` |
| `drest-cli` | The `drest` command-line client | `src/lib.rs` |
| `drest-wasm` | The simulator's bindings for the browser | `src/lib.rs` |
| `web/` | The visualizer, in React and TypeScript | `src/App.tsx` |

## The interfaces everything rests on

Four small interfaces separate the logic from the outside world. They are what makes the simulator possible.

- **`Storage`** (`get`, `put`, `delete`): a place for keys and values. `MemStorage` keeps them in memory, `LsmStorage` on disk.
- **`Disk`** (create, append, read, sync, rename, delete and so on): a flat directory of files. `FsDisk` is the real file system. `MemDisk` is a fake one that can lose whatever was not synced, as a real disk does when power fails.
- **`Node`**: protocol code. A node never acts on its own; it reacts to four events: it starts, a message arrives, a timer fires, a client asks for something.
- **`Context`**: what a node may do while it reacts: send a message, set a timer, answer a client, read the time, draw a random number, and report its role, the log entries it applies and its snapshots, so they can be checked. Its disk is handed to it when it is created.

The **state machine** applies one command at a time to a `Storage` and returns the answer. It is deterministic: the same commands in the same order always give the same answers and the same contents. Replication relies on this. If every node applies the same commands in the same order, every node holds the same data.

## A single node on disk: the LSM-tree

Used by `drest --data-dir` and by naive replication. Reasons in [ADR 13](adr/0013-build-an-lsm-tree-storage-engine.md), spec in [milestone 2](milestones/m2-single-node-on-disk.md).

**A write:**

1. The change is appended to the **write-ahead log**, and the log is synced: the call waits until the bytes are on the disk.
2. The change goes into the **memtable**, a sorted map in memory. A delete is stored as a **tombstone**, a marker that hides older values.
3. If the log of the current memtable has reached 4 MiB, the memtable is written out as an **SSTable**, an immutable sorted file, and a new log starts.
4. If there are now 4 SSTables, they are merged into one (**compaction**): the newest version of each key survives, tombstones go away.
5. The call returns. Steps 3 and 4 run inside the call; there are no background threads.

**A read** looks in the memtable, then in the SSTables from newest to oldest, and stops at the first value or tombstone. A **Bloom filter** in each SSTable skips most files that do not hold the key.

**After a crash**, the node reads the **manifest**, which names the live SSTables and the current log, and replays the log into a new memtable. Every write that had returned is there. An incomplete last record is a write that never returned, and is dropped. Damage anywhere else stops the start with an error, apart from one case the log cannot tell from an interrupted write ([known limits](milestones/m2-single-node-on-disk.md#known-limits)). Files left behind by an interrupted flush or compaction are deleted.

If any step of a write fails, the engine refuses further writes until it is reopened, because it no longer knows what reached the disk.

## The cluster: Raft

**The problem.** Several nodes hold copies of the data. Nodes crash, and the network can split them into groups that cannot talk to each other. A write that was confirmed must never be lost, and no client may read a value older than one already confirmed.

**The idea.** The nodes agree on one ordered list of operations, the **log**, and each applies it to its own state machine. An operation counts only once a **majority** of nodes has stored it. Any two majorities share at least one node, so whoever leads next can always find it. A cluster of 3 keeps working with 1 node down, and a cluster of 5 with 2.

Reasons in [ADR 12](adr/0012-use-raft-for-consensus.md), specs in [milestone 4](milestones/m4-raft-basic.md) and [milestone 5a](milestones/m5a-linearizable-reads-and-snapshots.md).

### Electing a leader

Time is divided into numbered **terms**, each with at most one leader. Every node is a **follower**, a **candidate** or the **leader**.

1. The leader sends a heartbeat every 50 ms.
2. A follower that hears nothing for 150 to 300 ms, chosen at random, starts a new term, becomes a candidate and asks for votes. The random wait makes it unlikely that two nodes start together.
3. A node votes at most once per term, and only for a candidate whose log is at least as up to date as its own. So a node that lacks a committed entry cannot win.
4. A candidate with the votes of a majority, its own included, becomes the leader. It appends an empty entry of its term, which lets it commit what earlier leaders left unfinished.
5. A node that sees a higher term becomes a follower in it.

### A write, end to end

```mermaid
sequenceDiagram
  participant C as Client
  participant L as Leader
  participant F1 as Follower A
  participant F2 as Follower B
  C->>L: put x = 1 (client 7, operation 12)
  Note over L: append to the log, sync
  L->>F1: AppendEntries
  L->>F2: AppendEntries
  Note over F1: append, sync
  F1->>L: stored
  Note over L: 2 of 3 have it: committed.<br/>Apply to the state machine
  L->>C: ok
  Note over F2: append, sync
  F2->>L: stored
  L->>F1: next AppendEntries says it is committed
  L->>F2: next AppendEntries says it is committed
  Note over F1,F2: apply
```

- A client that asks a node that is not the leader is told **not leader**, with the leader's id if the node knows it, and tries there.
- `AppendEntries` also carries the index and term of the entry before the new ones. A follower whose log does not match refuses, and the leader goes back until the logs agree. Conflicting entries of the follower are removed; they were never committed.
- A leader counts copies only for entries of its own term; earlier entries are committed along with them. This is a known trap in Raft (section 5.4.2 of the paper).

### Retries: client sessions

A client that gets no answer cannot know whether its operation took effect, so it asks again. To keep the operation from being applied twice, each client numbers its operations and a retry keeps its number. The state machine remembers the last number it applied for each client, with the answer. If it meets that operation again, it returns the remembered answer and changes nothing.

### A read, end to end

Reads do not go through the log (**ReadIndex**). In milestone 4 they did; milestone 5a replaced that.

The danger is a leader that was cut off and replaced without knowing it: it would answer with old data. So:

1. The leader waits until it has committed an entry of its own term.
2. It notes its current commit index and sends a round of `ReadHeartbeat` messages.
3. When a majority, itself included, has answered in the same term, no newer leader had been elected when the read arrived.
4. Once it has applied the log up to the noted index, it answers from its state machine.

Rounds are numbered, and one round can confirm many waiting reads.

### Snapshots

Without snapshots the log would grow forever. After applying every 100th entry, a node saves a **snapshot**: all keys and values, the client sessions, and the index and term of the last entry included. (A node that has just joined and does not know the members yet skips it and takes the next one.) Then it removes those entries from its log. Each node does this on its own.

A follower that needs entries the leader has already removed gets the leader's whole snapshot, in one `InstallSnapshot` message.

### Changing the members

Nodes can be added to a cluster and removed from it, one at a time, while it works. Spec: [milestone 5b](milestones/m5b-membership-changes.md). The simulator does it when asked to (see [below](#the-simulator)); by default, the members of a run are fixed.

**The configuration** lists the members: the **voters**, which count for majorities, and the **learners**, which only receive the log. It travels in the log as an entry of its own. A node uses the latest configuration in its log as soon as it holds it, committed or not; if that entry is removed, the previous configuration is back. The first nodes of a cluster write the initial configuration to their disk. A node that joins later starts with an empty disk and no configuration, and waits for the leader.

- **Adding a node** takes two entries. The first makes it a learner. Once it holds everything that was committed when it was added, the second makes it a voter. Without the first step, an empty node would count for majorities while it cannot help yet.
- **Removing a node** takes one entry. A leader that removes itself leads until that entry is committed, without counting itself, then steps down, and the others elect a new leader.
- **One change at a time.** With one node of difference, any majority of the old members and any majority of the new ones share a node, so there can never be two leaders in a term. The leader answers **busy** while a change is not committed, and until it has committed an entry of its own term: before that, it may not know of a change made by an earlier leader.
- **An id is used once.** A node removed from the cluster never comes back with its old id. It would have an empty disk and no memory of the votes it gave, while a member that missed its removal still counted on it: two leaders could be elected. It joins again as a new node, with an id higher than any used before.
- **Between 3 and 5 voters.** The leader refuses a change that would leave fewer or more.
- **Votes are ignored while the leader works.** A removed node may not know it was removed, and it hears nothing any more, so it could keep asking for votes and disturb the cluster. A leader, and a node that heard from its leader less than 150 ms ago, do not react to requests for votes.

### What is on disk, and what is not

| On disk | Only in memory |
| --- | --- |
| Current term and vote | Role, and who the leader is |
| Log entries after the snapshot | Commit index and last applied index |
| The last snapshot | The state machine: keys, values and sessions |

A node syncs its term, vote and log **before** it sends anything that depends on them. A power failure can therefore never make it forget a vote it gave or an entry it said it had stored.

After a crash, a node loads its snapshot, learns from the leader how far the log is committed, and applies the entries in between. If the disk refuses a write, the node stops with a panic rather than carry on.

## What happens when something breaks

| Failure | What Drest does |
| --- | --- |
| A follower crashes | The others continue. When it returns, the leader sends the entries or the snapshot it lacks. |
| The leader crashes | Followers stop hearing heartbeats and elect a new leader. Clients time out and retry; sessions prevent double effects. |
| Power fails during a write to disk | The incomplete last record is dropped on restart. It had not been acknowledged. |
| The network splits | The side with a majority continues, electing a leader if it lacks one. The other side cannot commit writes or answer reads. |
| A cut-off leader comes back | It sees the higher term, becomes a follower and tells waiting clients **not leader**. Its uncommitted entries may be replaced. |
| A message is lost | Entries, votes and read rounds are sent again by later heartbeats or elections. |
| Most nodes are down | Nothing is answered until a majority is back. Drest prefers no answer to a wrong one. |

## The simulator

It runs a whole cluster in one thread, with everything around the nodes simulated. Reasons in [ADR 4](adr/0004-build-the-simulator-before-raft.md), spec in [milestone 3](milestones/m3-deterministic-simulator.md).

**One number decides everything.** Every random choice comes from a generator started from the **seed**: delays, losses, crashes, what clients ask. The same seed and settings give the same run, byte for byte, natively and in the browser. A bug found once can always be replayed.

**The loop.** A queue holds everything due to happen, ordered by time and then by the order in which it was scheduled. The simulator takes the first item, moves the clock to its time, runs it, and queues what follows. No real time passes, so 10 simulated seconds take a few milliseconds.

**Defaults:** 3 nodes, 3 clients, 5 keys, 10 simulated seconds. About half of the operations are puts, 40% gets, 10% deletes. A client waits 100 ms for an answer before it tries the next node.

**What it breaks:**

- messages take 1 to 10 ms, so they arrive out of order, and 1% are lost;
- every 100 to 1,000 ms there is a fault. Two times in three a node crashes, and half of those crashes are power failures, which also lose what was not synced. Otherwise the network splits in two, unless it is split already. Both last 100 to 1,000 ms.

**Changing members** (`--membership`, off by default). Every 500 to 1,500 ms the simulator asks the leader to add a new node or to remove a member, at random, unless it still waits for an earlier answer (1,000 ms at most). It starts a node just before asking for it to be added, always with an id never used before. It takes as members the last configuration that a node applied: clients talk only to those, and a node that left stops for good within 300 ms. In that time it does not know it was removed, so it can try to disturb the others.

**What it does not break:** disks never return errors or corrupt data during a run (separate tests in `drest-storage` cover damaged files), messages are never duplicated, and all nodes share one perfect clock.

### How a run is judged

| Check | What it demands | When |
| --- | --- | --- |
| Lost write | A `get` never misses a `put` that was confirmed before it started | During the run |
| Election safety | At most one leader per term | During the run |
| State machine safety | No two nodes apply different entries at the same index | During the run |
| At most once | No client operation takes effect twice on the same state machine | During the run |
| One change of members at a time | Each configuration a node starts to use has 3 to 5 voters and differs from its last one by one node; one from a snapshot, which may skip several changes, is the one committed at that point | During the run |
| Linearizability | Some order of all operations, respecting real time, explains every answer | At the end |

**Linearizability** is the strongest: to the clients, the cluster must look like a single map handling one operation at a time. The checker searches for such an order, one key at a time, with the algorithm of Wing and Gong and the cache of Lowe. An operation that never got an answer may or may not have happened, so it tries both.

**Who checks the checks?** `naive.rs` replicates data in a way that is **wrong on purpose**: it answers the client first and copies the write afterwards. The simulator must find its bug. With default settings, 975 of seeds 0 to 999 violate a check with naive replication, and none with Raft (measured on 2026-12-22).

The rules that keep runs reproducible (no real clock, no system randomness, no threads, no hash maps) are in [`AGENTS.md`](../AGENTS.md); `clippy.toml` enforces part of them in CI.

## The visualizer

`drest-wasm` compiles the simulator to WebAssembly. The page asks it to run a seed, gets back a **trace**, a text file with one event per line ([format](trace-format.md)), and replays it. The page contains no simulation logic, so what you see is what the Rust code did. With **Nodes join and leave**, the members on the page are those the latest leader uses; other nodes may still use older ones. How to run it: [`web/README.md`](../web/README.md).

## File formats

The LSM-tree uses binary files, with little-endian integers. Raft uses records with JSON inside, which are larger but readable. The code comments at the top of each file are the reference; this is a summary.

### LSM-tree

| File | Content | Code |
| --- | --- | --- |
| `NNNNNN.log` | Write-ahead log. Each record: payload length, payload CRC32 and header CRC32 (4 bytes each), then a tag (1 put, 2 delete), the key length, the key and the value. | `wal.rs` |
| `NNNNNN.sst` | SSTable. Data blocks of about 4 KiB, each with a CRC32; an index with the first key of each block; a Bloom filter with 10 bits per key and 7 hashes; a 44-byte footer ending in `DRESTSST`. | `sstable.rs` |
| `MANIFEST` | `DRESTMF1`, the next file number, the current log, the live SSTables from oldest to newest, a CRC32. | `manifest.rs` |

Logs and SSTables take their numbers from one shared counter.

### Raft

Every record has the same 12-byte header as the LSM-tree's log (payload length, payload CRC32, header CRC32), then a JSON payload (`crates/drest-raft/src/log.rs`).

| File | Content |
| --- | --- |
| `raft.log` | Changes in order: `Initial` (the members the cluster starts with), `Vote` (term and vote), `Append` (one entry), `Truncate` (remove entries from an index on), `Base` (the log starts after this index, which a snapshot covers). |
| `raft.snapshot` | One record: index, term, all keys and values, all client sessions, the configuration as of its last entry. |

### Replacing a file safely

The manifest, the snapshot and a shortened Raft log are never edited in place. A new file is written and synced, then renamed over the old one, then the directory is synced. A crash leaves the old file or the new one, never a mix. A node saves its snapshot before it shortens its log; if a crash falls in between, the next start finishes the job.

## Known limits

- The cluster exists only in the simulator.
- Each Raft node keeps all its data in memory, and a snapshot is written and sent whole, whatever its size.
- A Raft log or snapshot written before membership changes has no configuration and cannot be used any more.
- Client sessions are never deleted.
- Damage to the payload of the very last record of `raft.log`, or records at its end overwritten with zeros, look the same as an interrupted write, so they are dropped without an error. The LSM-tree's log has the same limit.
- After a power failure, a node can refuse to start, without losing data, if the file system leaves the first bytes of an interrupted write followed by zeros. Both logs recognize zeros only when they begin where a record would. The simulated disk never leaves zeros.
- Only the leader answers reads.
- There are no range scans, no transactions and no sharding.

## Glossary

| Term | Meaning |
| --- | --- |
| **Applied** | Carried out on a node's state machine. Only committed entries are applied. |
| **Bloom filter** | A small summary of a set of keys. It can say "certainly not here" or "maybe here". |
| **Committed** | Stored by a majority, and so permanent. |
| **Compaction** | Merging SSTables into one, dropping old values. |
| **Configuration** | The members of the cluster: which nodes are voters and which are learners. |
| **Consensus** | Several computers agreeing on something although some may fail. |
| **CRC32** | A checksum: a short number computed from data, used to notice damage. |
| **Heartbeat** | A message by which the leader shows it is alive. |
| **Index** | An entry's position in the log, from 1. |
| **Learner** | A member that receives the log but does not vote or count for majorities, while it catches up. |
| **Linearizable** | Behaving, to every client, like a single copy that handles one operation at a time. |
| **LSM-tree** | Log-structured merge-tree: storage that collects writes in memory and writes them out as sorted files, merged later. |
| **Majority**, or quorum | More than half of the nodes: 2 of 3, 3 of 5. |
| **Memtable** | The sorted map in memory that holds the latest writes of an LSM-tree. |
| **Oracle** | A test or check that decides whether the code is correct. |
| **Partition**, or network split | A failure in which groups of nodes cannot reach each other. |
| **ReadIndex** | Raft's way to answer reads safely without writing them to the log. |
| **Seed** | The number that decides every random choice of a simulated run. |
| **Session** | What the cluster remembers about a client so that its retries have no second effect. |
| **Snapshot** | A saved copy of the whole state, which replaces the log entries that produced it. |
| **SSTable** | Sorted string table: an immutable file of sorted keys and values. |
| **State machine** | The part that applies commands in order. The same commands give the same state. |
| **Sync** | Making the operating system put written data on the disk, so it survives a power failure. |
| **Term** | A numbered period of Raft with at most one leader. |
| **Tombstone** | A marker that says a key was deleted. |
| **Trace** | The record of everything that happened in a simulated run. |
| **Voter** | A member that votes and counts for majorities. |
| **Write-ahead log** | A file where each change is saved before it is carried out, so it can be repeated after a crash. |

## Further reading

- Diego Ongaro and John Ousterhout, [In Search of an Understandable Consensus Algorithm](https://raft.github.io/raft.pdf): the Raft paper.
- Diego Ongaro, [Consensus: Bridging Theory and Practice](https://github.com/ongardie/dissertation): the thesis, with client sessions (section 6.3) and ReadIndex (section 6.4).
- Maurice Herlihy and Jeannette Wing, "Linearizability: A Correctness Condition for Concurrent Objects" (1990).

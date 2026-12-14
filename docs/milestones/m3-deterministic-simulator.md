# Milestone 3: Deterministic simulator

**Status:** done on 2026-12-14.

## Goal

A simulator that runs a whole Drest cluster inside one process: nodes, network, clock, disks and clients are all simulated, and a single number, the **seed**, decides every choice. The same seed always produces the same run, byte for byte, so any bug the simulator finds can be replayed exactly ([ADR 4](../adr/0004-build-the-simulator-before-raft.md)).

Raft only arrives in milestone 4. To show that the simulator does its job, this milestone runs a **naive replication protocol that is wrong on purpose**: the simulator must find, on its own, a seed in which a write the client saw confirmed is lost, and the visualizer must replay that seed in the browser.

## Design

```text
seed ──▶ Rng ──▶ scheduler ──▶ event queue (time, sequence)
                     │
       ┌─────────────┼──────────────┬───────────────┐
       ▼             ▼              ▼               ▼
   nodes (Node)   network       clients         faults
   on MemDisk     delay, drop,  workload,       crash, restart,
                  partitions    history         power loss, partitions
                     │
                     ▼
              trace (JSON Lines) ──▶ visualizer
              history ──▶ checker ──▶ violation
```

### Randomness

- One seeded pseudo-random generator, `Rng`, implemented in `drest-sim` with a documented algorithm (SplitMix64 to expand the seed, xoshiro256\*\* to generate). No `rand` crate: the sequence for a seed must never change because a dependency was updated, and must be identical on native and WebAssembly builds.
- Seeds are integers from 0 to 2^53 − 1, so that JavaScript reads them exactly.
- Every random choice in a run (message delays, drops, faults, client requests) comes from this generator, derived from the run's seed.

### Time and scheduling

- Simulated time in milliseconds, starting at 0. Nothing reads the real clock.
- The scheduler keeps one queue of pending events ordered by (time, sequence number), where the sequence number is the order in which events were scheduled. It takes the first event, runs it, and repeats until the run's time limit (default: 10 simulated seconds).
- Everything happens on one thread; a run of 10 simulated seconds takes a fraction of a real second.

### Node interface (`drest-core`)

- Protocol code is written as a `Node`: a state machine that reacts to events and never does I/O itself. It is told when it starts, when a message arrives, when one of its timers fires and when a client request arrives. It acts only through a context that lets it send messages, set timers, answer clients, read the current time, use its disk and draw random numbers.
- The simulator provides that context. Raft in milestone 4 implements the same `Node` interface, and a real network runtime can provide the context later without changing protocol code.
- Each node owns a `MemDisk` (milestone 2) and can open an `LsmStorage` on it.

### Network

- Every message takes a random delay (default 1 to 10 ms), so messages can arrive in a different order than they were sent.
- Every message can be lost (default probability 1%).
- A **partition** splits the nodes into two groups that cannot reach each other until it heals.
- A message to a crashed node is lost.

### Faults

Chosen at random from the seed, at default rates that make each kind happen in most runs:

- **Process crash:** the node loses its memory; its disk keeps everything written so far (`MemDisk::restart_process`).
- **Power loss:** the node loses its memory and the unsynced part of its disk (`MemDisk::crash`).
- **Restart:** a crashed node starts again after a random pause, from what is on its disk.
- **Partition** and **heal**, as above.

### Clients and checker

- A few simulated clients (default 3) send `put`, `get` and `delete` on a small set of keys. Every `put` writes a value never used before in the run.
- A client sends each request to node 1. If no answer arrives within a timeout (default 100 ms), it tries node 2, then node 3, and so on.
- The simulator records the **history**: when each request was sent, and when and how it was answered.
- The **checker** reads the history and reports a **lost write**: a `get` that returned something other than `v`, although a `put` of `v` on the same key had been confirmed before the `get` was sent, and no other `put` or `delete` on that key was sent before the `get` was answered. A correct system never triggers it. (A full linearizability checker comes in milestone 5.)

### Naive replication (deliberately wrong)

- A node that receives a client request applies it to its own `LsmStorage`, answers the client, and only then sends the write to the other nodes, which apply it when it arrives. Nothing is retried.
- If node 1 crashes after confirming a write and before the copies arrive, the clients move to node 2, which never got the write: a lost write.
- It lives in `drest-sim`, clearly marked as a broken example, and is deleted or kept only as a demo when Raft arrives.

### Traces

- Every run can write a trace in the [trace format](../trace-format.md), which goes to **version 1**:
  - `node` becomes optional, for events that belong to the whole cluster;
  - new kinds `network_partitioned` (field `groups`, an array of arrays of node ids), `network_healed`, and `violation` (field `description`), the checker's report;
  - `node_crashed` gets an optional `power_loss` boolean.
- The visualizer reads version 1 and the existing example trace is migrated.

### Command line

A binary `drest-sim` in the `drest-sim` crate:

- `drest-sim --seed 42 --trace run.jsonl` runs one seed and writes its trace;
- `drest-sim --seeds 0..1000` runs many seeds and prints the ones where the checker reports a violation;
- `--nodes`, `--duration` and `--no-faults` change the defaults.

### WebAssembly and visualizer

- `drest-wasm` exposes to JavaScript a function that runs a seed with options and returns the trace, plus one that searches seeds for a violation without building traces and one that gives the largest seed. Built with `wasm-bindgen` and `wasm-pack`. (The search and the largest seed were added in pull request #21 and accepted by the maintainer on 2026-12-14.)
- The visualizer gets a seed field and a **Run** button that run the real simulator in the browser, plus a **Find a bug** button that tries seeds one after another until the checker reports a violation. A violation is shown on the timeline.
- Loading a trace file stays possible.

## Oracle

The maintainer owns these; agents may not weaken them.

1. **Determinism:** for every seed from 0 to 199, two runs in the same process produce byte-identical traces. A **reference trace** for seed 42 is committed in the repository; the native build must produce it exactly, and so must the WebAssembly build, run in the visualizer's test suite. A change that alters the reference trace on purpose regenerates it in the same pull request and says why.
2. **The simulator finds the bug:** with naive replication on 3 nodes and default settings, the checker reports a lost write for at least one seed from 0 to 999. Replaying a reported seed reports the same violation at the same simulated time.
3. **No false alarms:** with a single node (nothing to replicate, every write synced) and the same faults, the checker reports nothing for any seed from 0 to 999. The checker also has unit tests on hand-written histories, both with and without a lost write.
4. **Faults really happen:** across seeds 0 to 999 with default settings, every fault kind (process crash, power loss, restart, partition, heal, lost message) happens at least 100 times in total. Turning faults off is not a way to pass oracle 3.
5. **Determinism rules are enforced:** a workspace `clippy.toml` forbids `HashMap`, `HashSet`, `std::time::Instant`, `std::time::SystemTime` and `std::thread::spawn` in non-test code, and CI runs clippy with `-D warnings`.

## Known limits

- All nodes share one perfect clock; clock drift between nodes is not simulated.
- Messages are never duplicated.

## Out of scope

Raft (milestone 4), linearizability checking (milestone 5), disk corruption inside the simulator (covered by the milestone 2 tests), message duplication, clock drift, a real network runtime, publishing the visualizer (milestone 6).

## Plan

Three pull requests, each working on its own:

1. **Engine:** `Rng`, scheduler, `Node` interface, network with delays and losses, clients, history and checker, trace version 1, naive replication, the `drest-sim` command, `clippy.toml`. Oracles 1 (native part), 3 (checker unit tests) and 5.
2. **Faults:** process crash, power loss, restart, partitions, seed search. Oracles 2, 3 and 4.
3. **Browser:** `drest-wasm`, the seed field, **Run** and **Find a bug** in the visualizer, the WebAssembly part of oracle 1.

## Done when

- [x] The oracle above is implemented and passes in CI.
- [x] The demo works by hand: in the visualizer, **Find a bug** finds a seed, and the timeline shows one node confirming a write and, later, another node answering without it. (Changed on 2026-12-14 by the maintainer: the simulator finds this lost write in both directions, and the demo shows the first seed it finds.)
- [x] The issues for this milestone are closed by pull requests that went through the review flow.

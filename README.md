# Drest

**Drest** (*Deterministic REplicated STore*) is a distributed key-value store built entirely by LLM agents and tested by deterministic simulation.

> Status: early design. Nothing runs yet.

## What it is

- **Replicated with Raft.** A cluster of nodes elects a leader and agrees on a single ordered log of operations, so data survives the loss of a minority of nodes.
- **Stored in an LSM-tree.** Each node persists data with a write-ahead log, an in-memory memtable and immutable sorted files merged by compaction.
- **Tested by deterministic simulation.** The whole cluster runs inside a simulator that controls the network, the disks and the clock. The simulator injects failures (crashes, partitions, slow or lost messages, disk errors), and the same seed always replays the same run, so every bug it finds can be reproduced exactly.
- **Visible in the browser.** The simulator compiles to WebAssembly and runs in a web visualizer: you can watch the nodes, break them and see the cluster recover.

## How it is built

Drest is an experiment in agent-driven engineering. A human owns the specifications, the architecture decisions and the correctness criteria; LLM agents write the implementation. Correctness is decided by the simulator and its invariants, not by manual code review.

## Roadmap

0. Workshop: agent guidelines, issue-to-merge workflow, CI, simulation trace format, visualizer skeleton.
1. Single node, in memory (`put`, `get`, `delete`).
2. Single node on disk with an LSM-tree, plus crash tests.
3. Deterministic simulator: simulated network, clock and disk.
4. Raft: leader election and log replication, checked by invariants.
5. Full Raft: snapshots, membership changes, linearizable reads verified by a checker.
6. Showcase: write-ups and a public visualizer.

## Tech

- Rust for the store and the simulator.
- TypeScript for the visualizer, with the simulator compiled to WebAssembly.

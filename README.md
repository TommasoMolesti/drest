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

From the workshop (milestone 0) to Raft with snapshots and membership changes (milestone 5) and a public showcase (milestone 6). See [`docs/roadmap.md`](docs/roadmap.md), the current milestone in [`docs/milestones/`](docs/milestones/) and the decisions taken so far in [`docs/decisions/`](docs/decisions/).

## Tech

- Rust for the store and the simulator.
- TypeScript for the visualizer, with the simulator compiled to WebAssembly.

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE) or <https://www.apache.org/licenses/LICENSE-2.0>)
- MIT license ([LICENSE-MIT](LICENSE-MIT) or <https://opensource.org/licenses/MIT>)

at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in the work by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.

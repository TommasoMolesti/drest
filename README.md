# Drest

[![CI](https://github.com/TommasoMolesti/drest/actions/workflows/ci.yml/badge.svg)](https://github.com/TommasoMolesti/drest/actions/workflows/ci.yml)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](#license)

**Drest** (*Deterministic REplicated STore*) is a distributed key-value store built entirely by LLM agents and tested by deterministic simulation.

> Status: **beta**. A cluster runs Raft and survives crashes, power loss and network splits while nodes join and leave. It retries safely, keeps its logs short with snapshots and answers reads without the log. A linearizability checker finds no violation in thousands of simulated runs; a protocol that is wrong on purpose shows that the simulator does find bugs. It is a project to study, **not a database to use**: the cluster exists only inside the simulator, with no network server, and its data is not in the LSM-tree yet.

## What it is

- **Replicated with Raft.** A cluster of nodes elects a leader and agrees on a single ordered log of operations, so data survives the loss of a minority of nodes.
- **Durable.** Each Raft node keeps its log and snapshots on disk and its data in memory, rebuilt from them after a crash. A single node run with `drest --data-dir` keeps its data in an LSM-tree: a write-ahead log, an in-memory memtable and immutable sorted files merged by compaction. The two are not connected yet ([ADR 14](docs/adr/0014-keep-raft-state-in-memory-for-now.md)).
- **Tested by deterministic simulation.** The whole cluster runs inside a simulator that controls the network, the disks and the clock. The simulator injects failures (crashes, power loss, partitions, slow or lost messages), and the same seed always replays the same run, so every bug it finds can be reproduced exactly.
- **Visible in the browser.** The simulator compiles to WebAssembly and runs in a web visualizer: you can watch the nodes, break them and see the cluster recover.

The cluster runs only inside the simulator for now: there is no network server yet.

## Documentation

**New here? Take the [guided tour](docs/guide/README.md)**: it teaches how Drest works by breaking it in the visualizer, one problem at a time.

[`docs/architecture.md`](docs/architecture.md) is the reference: it explains how everything works today, from the crates to a write end to end, with a glossary. Then, as needed:

| Document | What it answers |
| --- | --- |
| [Architecture decision records](docs/adr/) | Why it was done this way |
| [Milestones](docs/milestones/) | What each step had to do, and the tests that decide it is correct |
| [Roadmap](docs/roadmap.md) | What comes next |
| [Trace format](docs/trace-format.md) | What a recorded run contains |
| [Workflow](docs/workflow.md) and [review](docs/review.md) | How a change gets to `main` |
| [Agent log](docs/agent-log.md) | What the agents got wrong and how it was caught |

## How it is built

Drest is an experiment in agent-driven engineering. A human owns the specifications, the architecture decisions and the correctness criteria; LLM agents write the implementation. Correctness is decided by the simulator and its invariants, not by manual code review.

## Roadmap

From the workshop (milestone 0) to Raft with snapshots and membership changes (milestone 5) and a public showcase (milestone 6). See [`docs/roadmap.md`](docs/roadmap.md), the current milestone in [`docs/milestones/`](docs/milestones/) and the architecture decision records in [`docs/adr/`](docs/adr/).

## Tech

- Rust for the store and the simulator.
- TypeScript for the visualizer, with the simulator compiled to WebAssembly.

## Try it

```console
$ cargo run -p drest-cli
drest> put x 1
OK
drest> get x
"1"
drest> exit
```

Without options, data lives in memory for the length of the session. With `--data-dir`, it is kept on disk and survives restarts and crashes:

```console
$ cargo run -p drest-cli -- --data-dir ./data
```

The deterministic simulator runs a whole cluster from a seed. It runs Raft by default; `--protocol naive` runs a replication protocol that is wrong on purpose, to show that the simulator finds bugs:

```console
$ cargo run -p drest-sim -- --seed 42 --trace run.jsonl
$ cargo run -p drest-sim -- --seeds 0..1000
$ cargo run -p drest-sim -- --seeds 0..1000 --protocol naive
$ cargo run -p drest-sim -- --seeds 0..1000 --membership
```

The same seed always gives the same run, byte for byte. The visualizer runs the same simulator in the browser, compiled to WebAssembly, lets you pick the protocol and whether nodes join and leave, and can search for a seed that breaks a check (needs Node.js and `wasm-pack`, see [`web/README.md`](web/README.md)):

```console
$ npm --prefix web ci
$ npm --prefix web run dev
```

## Development

Open the repository in [GitHub Codespaces](https://codespaces.new/TommasoMolesti/drest) or in VS Code with the Dev Containers extension: the container comes with Rust, Node and the GitHub CLI. To work locally instead, install [Rust](https://rustup.rs) and Node.js.

See [`CONTRIBUTING.md`](CONTRIBUTING.md) for how changes are made.

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE) or <https://www.apache.org/licenses/LICENSE-2.0>)
- MIT license ([LICENSE-MIT](LICENSE-MIT) or <https://opensource.org/licenses/MIT>)

at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in the work by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.

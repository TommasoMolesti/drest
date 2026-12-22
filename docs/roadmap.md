# Roadmap

Every milestone has a **demo** (what we can show) and an **oracle** (what tells the agents their work is correct). A milestone is done when its oracle passes in CI and its demo runs, not when the code "looks right".

The simulator comes **before** Raft: agents must never write consensus code without a strict referee already in place.

| # | Milestone | What gets built | Demo | Oracle |
| --- | --- | --- | --- | --- |
| 0 | Workshop | Agent guidelines, issue-to-merge workflow, CI, trace format, visualizer skeleton | An agent closes a trivial issue end to end; the visualizer replays a sample trace | CI green on every PR |
| 1 | Single node, in memory | `put`, `get`, `delete` on one node, behind the interfaces later milestones will reuse | A small command-line client | Unit and property tests against a reference map |
| 2 | Single node, on disk | LSM-tree: write-ahead log, memtable, SSTables, compaction | Kill the process mid-write, restart, data is there | Randomized crash tests compared against a reference model |
| 3 | Deterministic simulator | Simulated network, clock and disk; seeded scheduler; fault injection | Same seed, same run, byte for byte; the visualizer runs the real simulator in WebAssembly | Determinism check: two runs of a seed produce identical traces |
| 4 | Raft, basic | Leader election and log replication on 3 to 5 nodes | Kill the leader, watch a new one get elected | Invariants: at most one leader per term, committed entries never lost, logs never diverge after commit |
| 5a | Linearizability, snapshots, fast reads | A linearizability checker; snapshots and log compaction; reads with ReadIndex | A restarted node catches up from a snapshot; reads skip the log | The linearizability checker over the recorded client history |
| 5b | Membership changes | Adding and removing one node at a time | The cluster grows and shrinks while serving traffic | The linearizability checker, with members changing during the run |
| 6 | Showcase | Public visualizer, write-ups, case study | Anyone can open the page, pick a seed and break the cluster | People understand it |

How the result works today is in [`architecture.md`](architecture.md). Milestone details live in [`milestones/`](milestones/). Architecture decision records live in [`adr/`](adr/).

## Later, if it is still fun

Ideas we do not want to forget, in no particular order. None of these is planned yet.

- **Sharding (multi-Raft):** split the key space across several Raft groups.
- **Raft on the LSM-tree:** keep the state machine of a Raft node in the storage engine of milestone 2 instead of in memory ([ADR 14](adr/0014-keep-raft-state-in-memory-for-now.md)).
- **Transactions** across keys in different shards.
- **Long simulation runs** on a schedule (nightly, millions of seeds) with a dashboard of findings.
- **Bug museum:** every real bug the simulator found, with its seed, replayable in the visualizer.
- **Agent log as a write-up:** what the agents got wrong, how the oracle caught it, how the process changed.
- **Articles:** one per milestone; a series could also live on Beneath the Interface.
- **Comparison with real systems:** run the same workload shapes against etcd and compare behaviour under faults.
- **Network protocol:** a real TCP server and client once the simulated version is solid, so Drest can run outside the simulator.

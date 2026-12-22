# Drest visualizer

Web visualizer for Drest ([ADR 5](../docs/adr/0005-ship-the-visualizer-from-day-one.md), [ADR 10](../docs/adr/0010-build-the-visualizer-with-react-vite-and-typescript.md)). It runs the deterministic simulator in the browser, compiled to WebAssembly from `crates/drest-wasm`, and replays the result: nodes, messages moving between them, crashes, network splits and the checker's violations on a timeline to play, pause and step through.

- **Protocol** picks Raft (the default) or Naive replication, which is wrong on purpose. Nodes show their role, term, last applied log entry and, once they have one, the last entry their snapshot covers; with Naive they only show whether they are up. The event list shows snapshots taken and installed, and the `ReadHeartbeat` messages that confirm the leader before it answers a read.
- **Nodes join and leave** (Raft only) also adds nodes to the cluster and removes them during the run. A new node is first a learner, drawn hollow: it receives the log but does not vote. Then it becomes a voter. A node that is not a member is hollow too and says so, with its role: a leader that removed itself is **leaving**, while an **old leader** was removed by the others and does not know it. A removed node stays as an outline until another takes its place. Try seed 17: the cluster grows from 3 to 5 voters and shrinks back, and a leader is removed while it leads.
- **Run** simulates the seed in the field.
- **Find a bug** tries seeds from the one in the field until the checker reports a violation. With Raft it stops after 1,000 seeds and says it found none, as expected; with Naive it soon finds a lost write.
- **Open trace…** replays a trace file written in the [trace format](../docs/trace-format.md), such as one saved by `drest-sim --trace`.

It needs Node.js, Rust and [`wasm-pack`](https://github.com/wasm-bindgen/wasm-pack) (`cargo install wasm-pack`):

```bash
npm ci
npm run dev     # builds the WebAssembly module, then starts a development server
npm run lint
npm test        # builds the WebAssembly module, then runs the tests
npm run build   # static site in dist/
```

A hand-written example of a Raft election is in `public/traces/election.jsonl`.

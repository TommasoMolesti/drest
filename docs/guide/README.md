# A guided tour of Drest

This guide teaches how Drest works, one problem at a time, by breaking it in the visualizer. It assumes you are an engineer. It does not assume you know Raft, databases or Rust.

Each stop has the same parts: a **problem**, an **experiment** to run yourself, the **idea** that solves it, the **choice** made in Drest and what was given up for it, and a few **questions** to check that it is clear. The answers are folded under each question: try first.

Do them in order, one at a sitting. If you want the full picture in one place instead, read [the architecture](../architecture.md).

## Before you start

Start the visualizer. It needs Node.js, Rust and `wasm-pack` ([details](../../web/README.md)):

```bash
npm --prefix web ci
npm --prefix web run dev
```

Then open the address it prints. A run is ten simulated seconds, chosen by a number, the **seed**. The same seed always gives the same run, so you will see exactly the events this guide describes. To reach a moment, drag the timeline near it, then use ⏮ and ⏭ to move one step at a time. The newest event is at the top of the list.

## The stops

1. [A lost write](01-a-lost-write.md): why copying data to other machines is not enough.

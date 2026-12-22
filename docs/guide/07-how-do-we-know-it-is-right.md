# 7. How do we know it is right?

## The problem

You have seen how many ways this can go wrong, each needing a rare mix of events: a power cut *here*, a lost message *there*, a split at that very moment. Ordinary tests almost never hit them. When one does show up in production, it cannot be repeated, so it cannot be understood.

In Drest there is a second problem. The code was written by AI agents, and the person in charge does not read it. So "somebody checked the code carefully" is not available as an answer.

## The idea

**Put the whole world inside a program.** The network, the clocks, the disks and the clients are all simulated. The nodes run their real code and cannot tell the difference. One number, the **seed**, decides every random choice: how long a message takes, when the power goes, what a client asks.

- **Rare becomes ordinary.** Something breaks every second or less, and ten simulated seconds take a few milliseconds.
- **Every bug can be repeated.** You have used this all along: seed 1 does the same thing on your machine as on mine.

Then **judges** watch each run. They do not care how the nodes decided. They know what must never happen: two leaders in a term, two nodes with different entries at the same number, a confirmed write gone. At the end, the strictest one, which knows nothing about Raft at all, takes every question and answer the clients saw and looks for *some* order, on a single imaginary machine, that explains them all. If there is none, the cluster was not linearizable.

## Experiment 1: the judges at work

In the visualizer, choose **Raft** and press **Find a bug**: it tries 1,000 seeds and finds nothing. Choose **Naive** and press it again: it finds one almost at once.

The second result matters as much as the first. A judge that never complains might be right, or might be asleep. **Naive** is there to prove that it is awake.

## Experiment 2: break Raft yourself

This is the best one. You will change **one character**. In `crates/drest-raft/src/lib.rs`, search for `fn elected`:

```rust
self.votes.intersection(voters).count() > voters.len() / 2
```

It says that a leader needs *more than* half of the votes. Change `>` to `>=`. With three nodes, half is rounded down to 1, so now a node's own vote is enough. Run 1,000 seeds:

```bash
cargo run --release -p drest-sim -- --seeds 0..1000
```

984 of 1,000 runs now break a check. The messages are the ones you can already predict: `two leaders in term 2`, `different entries at index 102`. Stop 2 told you why.

Put it back when you are done:

```bash
git restore crates/drest-raft/src/lib.rs
```

## Who checks the judges?

Here is the honest part. A judge is code too, and agents wrote it. Several times one was found with a blind spot: it looked right, all was green, and a real bug would have passed. The [agent log](../agent-log.md) lists each case.

Some were found by reading. Others were found with the same trick you just used: **put a bug in on purpose, and see whether anybody notices.** When nobody does, the judge has a hole. The reviewer agent has caught several that way.

## The choice

| | Gained | Given up |
| --- | --- | --- |
| The simulator before Raft ([ADR 4](../adr/0004-build-the-simulator-before-raft.md)) | Not one line of Raft was written without a judge in place | No Raft for the first three milestones |
| Everything random comes from the seed | Every failure can be repeated exactly | Strict rules for the code: no real clock, no threads |
| The human owns the rules, agents own the code ([ADR 2](../adr/0002-humans-own-specs-agents-own-code.md)) | Correctness does not depend on reading the code | It depends on the rules being right. A wrong rule is followed faithfully |

**What this does not prove.** Thousands of runs without a violation are strong evidence, not a proof. And the simulated world is kinder than the real one: disks never return damaged data during a run, messages are never delivered twice, and all nodes share one perfect clock. The full list is in [the architecture](../architecture.md#the-simulator).

## Check yourself

**1. Why must the simulated nodes not read the computer's real clock?**

<details><summary>Answer</summary>

Because the same seed would then give a different run each time, and a bug found once could not be repeated.

</details>

**2. An agent makes a failing check pass by making the check less strict. How would you notice?**

<details><summary>Answer</summary>

Not from the colour of the tests: they are green. That is why changing a rule needs a separate pull request that says so, which only the maintainer can approve. It is also why it is worth asking of any green result: "would it be red if the code were wrong?"

</details>

**3. If you could ask for one more thing in the simulated world, what would it be?**

<details><summary>Answer</summary>

There is no single right answer. Good candidates: clocks that run at different speeds, messages delivered twice, disks that damage data. Pick one and think about which rule from stops 1 to 6 it would put under pressure.

</details>

## Where to go from here

- [The architecture](../architecture.md): the same ideas in one place, and where each lives in the code.
- [The decision records](../adr/): each choice, with its alternatives.
- [The agent log](../agent-log.md): what went wrong while building it.
- [The Raft paper](https://raft.github.io/raft.pdf): you can read it now. You already know most of what it says.

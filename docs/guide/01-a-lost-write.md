# 1. A lost write

## The problem

You keep data on one machine. The machine dies, and the data is gone. So you keep a copy on three machines. When a client writes a value to one of them, that machine saves it, answers "ok", and sends it to the other two.

It sounds right, and it works on every ordinary day. Drest has a version that does exactly this, called **Naive**, and it is wrong. This stop is about finding out why.

## Experiment 1: watch it fail

In the visualizer, choose the protocol **Naive**, type seed **1** and press **Run**. A red banner says a check failed. Go to these moments:

| Time | What happens |
| --- | --- |
| 1543 ms | Node 2 loses power. |
| 1855 ms | A client asks node 1 to store `k2 = v105`. |
| 1862 ms | Node 1 answers **ok**, then sends a copy to nodes 2 and 3. |
| 1868 ms | The copy for node 2 is lost: node 2 is still off. |
| 1916 ms | Node 2 comes back. Nobody tells it what it missed. |
| 1987 ms | Node 1 loses power. |
| 2101 ms | A client that got no answer from node 1 asks node 2 for `k2`. |
| 2110 ms | Node 2 answers **`v84`**, an old value. |

The client was told that `v105` was stored. A quarter of a second later, the cluster says it never happened. This is a **lost write**. (The banner says 2120 ms: that is when the answer reaches the client.)

Look at what did *not* go wrong. No disk was damaged, and node 3 had the right value all along. At every moment after 1916 ms, at least two nodes were running. Each node did its job. The mistake is in what "ok" meant.

**Is seed 1 bad luck?** No: 975 of the first 1,000 seeds break a check with Naive. Choose any seed and press **Find a bug** to see another one.

## The idea

Node 1 said "ok" when *it* had the value. That is a promise about the whole cluster, made by a node that knew only about itself.

What should it wait for?

- **For itself only?** That is Naive: the write is lost when that node goes away.
- **For all three?** Then nothing is ever lost, but one dead node stops every write. Three machines would be *less* reliable than one.
- **For a majority, two of three?** One node can be down and writes go on. And there is a fact about majorities that everything else in Drest rests on:

> Any two majorities of the same group share at least one member.

With three nodes, if a write is on two of them, then whichever two you ask later, at least one has it. You cannot pick two that both missed it.

## Experiment 2: the same rule, working

Now choose **Raft**, keep seed **1** and press **Run**. The faults come at different times from before, because the nodes send different messages, and so the random choices fall differently. Go to 4162 ms, where node 1 is down:

| Time | What happens |
| --- | --- |
| 4162 ms | A client asks node 3, the leader, to store `k0 = v77`. |
| 4169 ms | Node 3 sends the write to nodes 1 and 2. **It does not answer yet.** |
| 4173 ms | Node 2 receives it, stores it and says so. |
| 4177 ms | Node 3 hears from node 2. Two of three have it, so node 3 answers **ok**. |
| 4177 ms | The copy for node 1 is lost: node 1 is still off. It does not matter. |

The client waited 15 ms instead of 7. That is the price of an "ok" that is true.

With Raft, none of the first 1,000 seeds breaks a check.

## The choice

**A write is confirmed once a majority of the nodes has it on disk.** The reasons are in [ADR 12](../adr/0012-use-raft-for-consensus.md).

| | Gained | Given up |
| --- | --- | --- |
| Wait for a majority | A confirmed write survives the loss of any one node of three | Every write waits for the network |
| Refuse to work without a majority | The cluster never gives a wrong answer | With two nodes of three down, it gives no answer at all |

The second line is a real decision, not a detail. Some databases choose the opposite: they always answer, and sometimes the answer is old. That can be right for a "like" counter. It is not right for a bank balance. Drest prefers no answer to a wrong one.

A majority is necessary, but it is **not enough**. If two clients write to two different nodes at the same time, which write comes first? The nodes must agree on the *order* too. That is the job of the leader, and of the next stop.

## Check yourself

**1. In experiment 1, node 3 had `v105`. Why did that not help?**

<details><summary>Answer</summary>

Because node 2 answered alone. It did not know that it had missed anything, and nothing in Naive makes it ask. A copy helps only if whoever answers is certain to find it.

</details>

**2. A cluster has 4 nodes. How many must have a write before "ok"? How many can fail? Is it better than 3 nodes?**

<details><summary>Answer</summary>

Three of four, since two is not more than half. So only one can fail, the same as with three nodes: the fourth machine costs money and adds no safety. This is why clusters usually have 3 or 5 nodes.

</details>

**3. Suppose Naive waited for a majority before saying "ok", and changed nothing else. Would the read at 2110 ms be right?**

<details><summary>Answer</summary>

Not necessarily. Node 3 would have confirmed the copy, so the "ok" would be true: the value is on two nodes. But node 2 would still answer from its own old data. Writes need a rule, and reads need one too. Stop 5 comes back to reads.

</details>

**4. A client sends a write and gets no answer. Was it stored?**

<details><summary>Answer</summary>

It cannot know. Maybe the write never arrived, or maybe it was stored and the answer was lost. All it can do is ask again, and then the cluster must take care not to apply the same write twice. Stop 5 comes back to this.

</details>

Next: [one leader, one order](02-one-leader-one-order.md).

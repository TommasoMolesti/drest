# 2. One leader, one order

## The problem

[Stop 1](01-a-lost-write.md) gave us a rule: a write counts once a majority has it. Now two clients write at the same moment, one to node 1 and one to node 2, both to the same key. Node 3 receives the two copies in one order, node 1 in the other. Every write reached a majority, and still the nodes end with different values.

Copying *values* is not enough. The nodes must agree on the **order** in which things happened.

## Experiment: watch an order being made

Choose **Raft**, seed **42**, option **Nodes join and leave** off, and press **Run**.

**First, somebody must take charge.**

| Time | What happens |
| --- | --- |
| 0 to 181 ms | Nobody leads. Clients knock on every door and are told `error`. |
| 181 ms | Node 2 has waited long enough. It becomes a **candidate** in **term 1** and asks the others for their vote. |
| 185 to 186 ms | Nodes 1 and 3 vote for it. |
| 186 ms | Node 2 has a majority and becomes the **leader**. The page paints it green. |

**Then, everything goes through it.**

| Time | What happens |
| --- | --- |
| 195 ms | Node 1 refuses a client: `not leader, try 2`. |
| 203 ms | Client 3 sends `k3 = v1` to node 2. |
| 204 ms | Client 2 sends `k0 = v2` to node 2. |
| 210 and 213 ms | Node 2 sends both writes to the others with `AppendEntries`. |
| 220 ms | A majority has the first one. Node 2 **applies entry 2** and answers client 2. |
| 221 ms | Node 2 **applies entry 3** and answers client 3. |
| 230 ms | Node 3 applies entry 2 too, and entry 3 later. |

Client 3 sent its write first, but client 2's arrived first and got the lower number. That is fine. Neither had an answer yet, so either order is honest. What matters is that there is *one* order, and that every node follows it.

(Entry 1 is an empty one that every new leader writes. Stop 3 says why.)

## The idea

The nodes do not agree on values. They agree on a numbered list of operations, the **log**:

```text
index      1        2          3
entry    (empty)  k0 = v2    k3 = v1
```

- **One node, the leader, decides what comes next.** It gives each operation the next number and sends it to the others.
- Once a majority has stored an entry of the current leader's term, that entry is **committed**, and so are all those before it: they will never change. (Why "of the current leader's term"? There is a trap here, and stop 3 explains it.)
- Every node **applies** committed entries, strictly in order, to its own copy of the data. Same operations, same order, same result.

So the hard question, "do we have the same data?", becomes an easy one: "how far along the same list are you?" That is the `applied` number under each node.

Two details matter:

- **Terms.** Time is cut into numbered periods, each with at most one leader. A node votes once per term, and a leader needs a majority. Two leaders in one term would need two majorities, which share a node, and that node would have voted twice. The fact from stop 1 again.
- **Random waiting.** A node waits between 150 and 300 ms, at random, before it asks for votes. If all waited the same time, they would all stand at once, each vote for itself, and nobody would win.

## The choice

**Drest uses Raft, with one leader for everything** ([ADR 12](../adr/0012-use-raft-for-consensus.md)).

| | Gained | Given up |
| --- | --- | --- |
| One leader decides the order | Simple to reason about: one place, one order | All writes pass through one machine. More nodes make the cluster *safer*, not *faster* |
| Raft and not another algorithm | The best known one: used by etcd and CockroachDB, with a paper written to be understood | Others, such as Paxos, are more flexible. No detailed comparison was made |

How do large systems get past the limit of one leader? They split the data into many groups, each with its own leader. Drest does not; it is an idea for later in the [roadmap](../roadmap.md).

## Check yourself

**1. A client asks node 3 for a write and gets `not leader, try 2`. Why does node 3 not pass the request on by itself?**

<details><summary>Answer</summary>

It could, and some systems do. Drest keeps nodes simpler: only the leader handles requests, and the client learns where to go next time. The price is one extra trip when the client guesses wrong.

</details>

**2. Node 3 has applied entry 50, and the leader entry 53. Is node 3 wrong?**

<details><summary>Answer</summary>

No, only behind. Everything it has is right, up to entry 50. A node may be late, but never different. This is also why a client may not simply read from it: see stop 5.

</details>

**3. Why must a node vote only once per term, even if a better candidate asks later?**

<details><summary>Answer</summary>

Because two majorities could form with its help, one for each candidate, and one term would have two leaders giving the same number to different writes.

</details>

**4. Could the leader answer the client as soon as it has written the entry in its own log?**

<details><summary>Answer</summary>

That is the mistake of stop 1 again. If the leader dies before a majority has the entry, the next leader may never have seen it, although the client was told "ok".

</details>

Next: [when the leader dies](03-when-the-leader-dies.md).

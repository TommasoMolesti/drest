# 5. Reads and retries

## The problem

So far we protected writes. Two promises to the client are still open:

- **A read must not be old.** Once somebody has been told that `k0 = v117`, nobody may read the value before it.
- **A retry must not count twice.** A client that gets no answer asks again. If the operation is "transfer 100", twice is a disaster.

## Experiment 1: a leader that does not trust itself

Reading looks easy: the leader has the data, so let it answer. But remember stop 3: a node can *believe* it leads when it does not.

**Raft**, seed **1**. Go to 1134 ms, where node 3, the leader, is cut off.

| Time | What happens |
| --- | --- |
| 1165 ms | Client 1 asks node 3 for `k3`. Node 3 has a value for it, and **does not answer**. |
| 1317 ms | Node 2 becomes the leader on the other side, and later confirms new writes. |
| 1470 ms | Client 1, still waiting, asks node 2. |
| 1522 ms | Node 2 answers. |
| 1826 ms | The network heals, and node 3 finally says `not leader, try 2`. |

Node 3 was right to keep silent. While it was alone, the others were changing the data without it.

Now see how a leader makes sure. **Raft**, seed **42**, 197 ms:

| Time | What happens |
| --- | --- |
| 197 ms | A client asks node 2, the leader, for `k2`. |
| 200 ms | Node 2 sends a `ReadHeartbeat` to the others: "am I still your leader?" |
| 201 ms | Both reply. |
| 202 ms | The first reply arrives. With itself, that is a majority: node 2 answers. |

If a majority still follows it, then no newer leader had been elected when the question arrived. So nobody else can have confirmed a write that it does not know about.

One gap is left. A leader **just elected** has every confirmed entry in its log, but it may not know yet that the last ones *are* confirmed, so it has not applied them. In stop 3 you saw this: node 1 led from 5233 ms, and only at 5245 ms applied entry 143, which the old leader had already confirmed to a client at 5003 ms. Reading in between would have given an old value.

So a leader answers a read only when three things are true:

1. it has committed an entry of its **own term**, the empty one from stop 3, so it knows where the confirmed entries end;
2. a majority says that it still leads;
3. it has applied everything that was confirmed when the question arrived.

This is called **ReadIndex**.

## Experiment 2: three requests, one write

**Raft**, seed **1**. Go to 4545 ms. The network is split, with node 1 alone, and now node 2 loses power. The leader, node 3, has nobody left.

| Time | What happens |
| --- | --- |
| 4666 ms | Client 1 asks node 3 to store `k3 = v84`. No answer. |
| 4884 ms | It tried the others, and asks node 3 again. No answer. |
| 4984 ms | The network heals. |
| 4997 ms | The client asks node 3 a third time. |
| 5011 ms | Node 3 applies **one** entry, number 105, and answers **ok** three times. |

The client asked three times, and the write happened once. It works because each client numbers its operations, and a retry keeps the same number. "Client 1, operation 59" is the same operation however often it arrives.

The nodes remember, for each client, the last number applied and its answer. This is the client's **session**. It is part of the data that every node has, so a *new* leader recognizes a retry of something the old one did. It is in the snapshots too.

## The idea: linearizability

Both promises are parts of one, stronger one:

> To the clients, the cluster behaves like a **single machine that does one thing at a time**.

There are three nodes, crashes and a split network, and nobody outside can tell. The word for this is **linearizable**. It is what Drest promises, and stop 7 shows how it is checked.

## The choice

| | Gained | Given up |
| --- | --- | --- |
| Only the leader answers reads | Never an old value | The other nodes do not help with reading |
| Ask the others before each read | No write to disk for a read, unlike an earlier version of Drest that put reads in the log | One trip over the network per read. Many reads can share it |
| Remember every client | A retry is always safe | Sessions are never deleted, so they grow with the number of clients |

There is a faster way: the leader assumes that nobody can replace it for, say, 100 ms after a heartbeat, and answers alone in that time (a **lease**). But then being right depends on the clocks of different machines running at the same speed. Drest avoids it: nothing in it needs clocks to agree in order to be *correct*. They only affect how fast it recovers.

## Check yourself

**1. In experiment 1, node 3's value for `k3` might have been the right one. Why not answer anyway?**

<details><summary>Answer</summary>

It might, but node 3 cannot know. An answer that is usually right is exactly what this design refuses to give.

</details>

**2. A client reads from a follower and gets a value that is 20 ms old. When is that acceptable?**

<details><summary>Answer</summary>

When being slightly late does no harm: a profile picture, a counter of views. Many systems offer it as an option, because it is fast and takes work off the leader. It is not linearizable, so Drest does not.

</details>

**3. Two different clients both send `k0 = v5`. Is the second one treated as a retry?**

<details><summary>Answer</summary>

No. What identifies an operation is the client and its number, not its content. Both are applied.

</details>

**4. A client crashes and restarts, forgetting its number. What then?**

<details><summary>Answer</summary>

It must come back as a new client. If it used its old name and started again from operation 1, the cluster would take its new operations for old retries.

</details>

Next: [changing the members](06-changing-the-members.md).

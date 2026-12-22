# 3. When the leader dies

## The problem

Everything goes through the leader, so the leader is what will fail at the worst time. Three questions follow. Who notices? Who replaces it, without losing anything? And what if it was not dead at all, only cut off, and it comes back still believing it leads?

## Experiment 1: a clean handover

**Raft**, seed **42**. Go to 5007 ms.

| Time | What happens |
| --- | --- |
| 5007 ms | Node 2, the leader, loses power. |
| 5007 to 5225 ms | Clients keep trying. Node 3 still says `not leader, try 2`: it does not know yet. |
| 5225 ms | Node 1 has heard nothing for too long. It becomes a candidate in term 8. |
| 5227 ms | Node 3 votes for it. |
| 5233 ms | Node 1 leads, with 2 votes of 3. |
| 5245 ms | Its first entry is committed. The cluster works again. |

The cluster was down for about a quarter of a second, and no person did anything. Nobody *told* node 1 that the leader had died. A leader sends a **heartbeat** every 50 ms, and silence is the only signal.

## Experiment 2: the wrong candidate

Not every node may take over. **Raft**, seed **1**. Go to 3428 ms.

| Time | What happens |
| --- | --- |
| 3428 ms | Node 2 loses power. A moment before, it had applied entry 89. |
| 3489 and 3521 ms | Node 1, the leader, confirms two more writes, stored on nodes 1 and 3 only. |
| 3541 ms | Node 1 loses power too. Only node 3 is left, and nothing can be confirmed. |
| 3583 ms | Node 2 comes back, without those two writes. |
| 3804 ms | Node 2 is the first to stand for election. |
| 3807 ms | Node 3 answers, but **refuses its vote**: node 2 does not win. |
| 3810 ms | Node 3 stands itself. |
| 3828 ms | Node 2 votes for node 3, which now leads. |

If node 2 had won, it would have made the others follow *its* list, and two confirmed writes would be gone. The rule that saves them: **a node votes only for a candidate whose log is at least as up to date as its own.**

This is enough, because a confirmed write is on a majority and a winner needs the votes of a majority. The two share a node, and that node refuses anybody who lacks the write.

## Experiment 3: two leaders at once

**Raft**, seed **1**. Go to 1134 ms.

| Time | What happens |
| --- | --- |
| 1134 ms | The network splits: nodes 1 and 2 on one side, node 3, the leader, alone on the other. |
| 1145 ms on | Clients send writes to node 3. It accepts them into its log, but no answer comes. |
| 1317 ms | Nodes 1 and 2 elect node 2, in **term 2**. |
| 1317 to 1826 ms | **Two nodes are green.** Only node 2 gives answers. |
| 1826 ms | The network heals. Node 3 meets term 2, becomes a follower at once, and tells its waiting clients `not leader, try 2`. |

Two leaders sounds like a disaster, and here it is harmless. Node 3 can *believe* what it likes; to confirm a write it needs a majority, and it has only itself. The writes it had accepted were never confirmed to anybody, so they can be thrown away.

The term number settles the rest: **whoever sees a higher term steps down.** No clock is involved, and nobody has to decide who is right.

## The choice

| | Gained | Given up |
| --- | --- | --- |
| Silence means death | Simple, and needs no extra machine to watch | A slow leader can be replaced by mistake. That is safe, but wastes time |
| Wait 150 to 300 ms before standing | Few false alarms | About a quarter of a second with no answers at each failure |
| The side without a majority stops | Never two truths | Clients on that side get nothing until the network heals |

A shorter wait means a faster recovery but more false alarms. Drest uses the range suggested in the Raft paper.

**Why the empty entry?** A new leader may hold entries of an older term, and it cannot be sure they are committed just by counting copies: there is a rare case in which such an entry is on a majority and can still be replaced. So a leader counts copies only for entries of *its own* term, and older ones are committed along with them. Writing one empty entry at once means it does not have to wait for a client to do it. You saw this at 5245 ms in experiment 1: node 1 applied entry 143, left over from term 7, together with its own entry 144 of term 8.

## Check yourself

**1. In experiment 3, is it possible that node 3 confirmed a write after 1134 ms?**

<details><summary>Answer</summary>

No. It would need the word of one more node, and none could reach it. The one exception is a write whose confirmations had already arrived before the split.

</details>

**2. In a cluster of 5, the network splits 3 and 2. The old leader is on the side with 2. What happens on each side?**

<details><summary>Answer</summary>

The side with 3 elects a leader and works. The side with 2 keeps its old leader, which can confirm nothing. When the network heals, it sees the higher term and steps down.

</details>

**3. And if a cluster of 4 splits 2 and 2?**

<details><summary>Answer</summary>

Neither side has 3 of 4, so nothing is confirmed anywhere until it heals. One more reason for odd numbers.

</details>

**4. Can a leader be elected that has writes nobody confirmed?**

<details><summary>Answer</summary>

Yes. It keeps them, and they are committed together with its own first entry. If it fails before that, a later leader may keep them or replace them. The client was never told "ok", but it was never told "no" either. An unanswered write may or may not have happened, and both are honest. That is why clients need stop 5.

</details>

Next: [what survives a power cut](04-what-survives-a-power-cut.md).

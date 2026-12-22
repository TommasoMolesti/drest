# 6. Changing the members

## The problem

Machines get old. You want to replace one, or go from 3 to 5, without turning the cluster off.

But every rule so far says "a majority". A majority *of what*? If some nodes think the cluster has 3 members and others think it has 5, then two groups can each believe they are a majority, and share nobody. The fact that everything rests on is broken, and there can be two leaders in the same term.

## Experiment 1: a node joins

**Raft**, seed **17**, and tick **Nodes join and leave**. The line above the drawing says who votes, and how many are needed. Go to 937 ms.

| Time | What happens |
| --- | --- |
| 937 ms | Node 4 starts, with an empty disk. The leader, node 2, makes it a **learner**. It is drawn hollow. |
| 941 ms | Node 4 hears from the leader for the first time. |
| 956 ms | It receives the log and applies entries 1 to 25. |
| 958 ms | The leader makes it a **voter**. It is drawn filled, and a write now needs 3 of 4. |

Why the step in between? An empty node that votes at once raises the number needed for a majority and cannot help to reach it. As a learner it catches up first, at nobody's expense.

Keep going. At 3277 ms the cluster has 5 voters.

## Experiment 2: the leader is asked to leave

Same run. Go to 6859 ms. Node 6 leads, and node 1 is down.

| Time | What happens |
| --- | --- |
| 6859 ms | Node 6 writes an entry that removes *itself*. The page calls it `leader, leaving`. From here on it does not count itself. |
| 6879 ms | The others have the entry, so it is committed. Node 6 steps down. |
| 6924 ms | Node 6 stops, for good. Only its outline is left. |
| 7061 and 7068 ms | Nodes 5 and 2 stand almost together. With 4 voters, 3 votes are needed. Node 7 votes for node 5, so each has too few: **nobody wins**. |
| 7265 ms | After another random wait, node 2 tries again. Node 1 is back by now. |
| 7278 ms | Node 2 leads. |

That is a **split vote**, which the random waits make rare but not impossible. It costs time, never safety.

At 8231 ms the cluster is back to 3 voters.

(Curious? At 5628 ms you can see a different case. Node 3 is an `old leader`, cut off by a split. The others removed it, and it does not know.)

## The idea

**The list of members is itself an entry in the log.** So the nodes agree on it the same way they agree on everything else. One thing is special: a node uses the newest list it *has*, even before it is committed.

**Only one node at a time.** Go from 3 to 4 voters, and the majorities are 2 of 3 and 3 of 4. Try to pick two groups that share nobody: you would need 2 + 3 = 5 nodes, and there are only 4. With one change at a time, any old majority and any new one always share a node. The fact holds again.

Jump from 3 to 5 at once, and it fails: 2 of the old 3, and 3 of the new 5, can be five different nodes.

## The choice

| | Gained | Given up |
| --- | --- | --- |
| One node at a time | Simple rules, and the overlap is guaranteed | Going from 3 to 5 takes two changes, with 4 voters in between. Raft has another way, *joint consensus*, that changes many at once and is harder to get right |
| New nodes learn before they vote | A new node counts for majorities only once it has caught up, or nearly: it does so in one round, so on a busy cluster it may still be a little behind | Adding takes two steps |
| **A removed node's number is never used again** | No node returns having forgotten its vote | A machine that comes back needs a new number |
| 3 to 5 voters | At least one failure is always survived | No larger clusters |

The third line is worth a story. The first version allowed a removed node to return with the same number and an empty disk. That was what the spec said, and the spec was wrong. The node had forgotten its votes and its log, while a member that had missed its removal still counted on it. The reviewer agent wrote a test with random faults and found runs that broke the rules: two leaders could both confirm writes. The maintainer decided for new numbers. It is in the [agent log](../agent-log.md).

## Check yourself

**1. A cluster has 3 voters and one is dead. You want to replace it. Is it better to remove it first, or add the new one first?**

<details><summary>Answer</summary>

Add first. With 4 voters a write needs 3, and there are exactly 3 alive: it works, though with nothing to spare until the dead one is removed. In Drest you have no choice: removing first would leave 2 voters, and the leader refuses to go below 3.

</details>

**2. Why does the leader refuse a second change while the first is not committed?**

<details><summary>Answer</summary>

Because two changes in progress are a jump of two nodes. Some nodes would have the list before both, others the list after both, and those two may have majorities that share nobody.

</details>

**3. A removed node does not know it was removed. It hears no heartbeats and asks for votes, again and again, with higher and higher terms. What stops it from disturbing the others?**

<details><summary>Answer</summary>

A node that heard from its leader a moment ago ignores requests for votes. As long as the leader works, nobody listens to the one outside.

</details>

Next: [how do we know it is right?](07-how-do-we-know-it-is-right.md)

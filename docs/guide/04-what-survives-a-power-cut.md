# 4. What survives a power cut

## The problem

In stop 3 a node lost power, came back, and took part again as if nothing had happened. For that, it must remember some things exactly. And there is a trap: when a program writes to a file, the operating system says "done" while the bytes are still in memory. Cut the power, and they are gone.

A second problem hides behind the first. The log grows with every write, forever. A node that restarts after a year would have to replay the whole year.

## Experiment: a node that missed too much

**Raft**, seed **42**. Go to 3095 ms and watch node 1.

| Time | What happens |
| --- | --- |
| 3095 ms | Node 1 loses power. A moment before, it had applied entry 94. |
| 3388 and 3445 ms | Nodes 2 and 3 reach entry 100. Each **takes a snapshot** and removes entries 1 to 100 from its log. |
| 3885 ms | Node 1 comes back. It shows `applied 0`: what it had in memory is gone. |
| 3886 ms | The leader wants to send it the entries it lacks, but no longer has them all. It sends `InstallSnapshot` instead. |
| 3891 ms | Node 1 **installs the snapshot**: `applied 100`, in one step. |
| 3901 ms | It applies entries 101 to 104 from the log. It has caught up. |

Now go to 4503 ms, where node 3 restarts after a crash. It has its own snapshot, so it shows `applied 100` at once, and only needs the leader to tell it how far the log is committed.

## The idea

**Write it down before you say it.** A node puts three things on disk, and waits until they are really there (a **sync**), *before* it sends any message that depends on them:

| On disk | What would go wrong without it |
| --- | --- |
| The current term and its vote | After a restart it could vote again in the same term: two leaders |
| The log entries | It said "I have it", the leader counted it, and it does not have it: a lost write |
| The last snapshot | The entries it replaced are gone, so it could not rebuild the data |

Everything else can be forgotten: who leads, how far the log is committed, even the data itself. All of it can be rebuilt from those three.

**A snapshot replaces history with its result.** You do not need a hundred writes to `k0` if you know what `k0` is now. Every 100 entries, a node saves all its data to one file, and drops those entries.

A power cut can also fall in the middle of a write to disk. Each record carries a **checksum**, a number computed from its bytes. On restart, an incomplete last record is recognized and dropped. That is safe: the node had not finished writing it, so it had not told anybody.

## The choice

| | Gained | Given up |
| --- | --- | --- |
| Sync before every answer | A vote or an entry is never forgotten | Speed: waiting for the disk is the slowest part of a write on a real machine |
| Data in memory, log and snapshot on disk | Simple, and easy to get right ([ADR 14](../adr/0014-keep-raft-state-in-memory-for-now.md)) | The data must fit in memory, and each snapshot writes all of it again |
| Snapshot every 100 entries | Short logs, and snapshots happen often in the tests | Far too often for a real system |

**What about the LSM-tree?** Drest also has a storage engine made for data larger than memory ([ADR 13](../adr/0013-build-an-lsm-tree-storage-engine.md)). It works, and the command-line client uses it: `cargo run -p drest-cli -- --data-dir ./data`. But the cluster **does not use it yet**. Its idea is close to what you just saw: a log first, then sorted files that never change. [The architecture](../architecture.md#a-single-node-on-disk-the-lsm-tree) explains it in one page.

## Check yourself

**1. A follower stores an entry, answers "stored", and only then syncs. The power goes in between. What can go wrong?**

<details><summary>Answer</summary>

The leader may have counted it to reach a majority and told the client "ok". Now one of those copies does not exist. If the leader also dies, the write can be lost.

</details>

**2. Why is it safe to forget which entries are committed?**

<details><summary>Answer</summary>

Because it can be learned again. The leader says it in its next message, and a new leader finds out by committing its first entry. Until then the node applies nothing, which is late but never wrong.

</details>

**3. Each node takes its snapshots on its own, without asking the leader. Why is that safe?**

<details><summary>Answer</summary>

A snapshot covers only applied entries, so only committed ones, which are the same on every node. Node 2's snapshot at entry 100 has the same contents as node 3's.

</details>

Next: [reads and retries](05-reads-and-retries.md).

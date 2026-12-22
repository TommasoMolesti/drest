# Milestone 5b: membership changes

**Status:** done on 2026-12-22. Approved on 2026-12-21; changed on 2026-12-22: the id of a removed node is never used again (see [Removed nodes](#removed-nodes)), and oracle 3 says what it demands of a snapshot.

The second half of milestone 5 (split from 5a by the maintainer on 2026-12-21).

## Goal

The cluster's members stop being fixed for a run. While clients keep reading and writing, the simulator adds nodes to the cluster and removes them, one at a time, between 3 and 5 voting members. The linearizability checker of milestone 5a stays the referee: changing members must never lose a write or serve a stale read.

The demo: in the visualizer, a run where the cluster grows from 3 to 5 nodes and shrinks back, with a new node catching up before it votes, a removed leader handing over, and the clients answered throughout.

## Design

Single-server changes, as in chapter 4 of Ongaro's thesis, with the correction he published in 2015 (a leader commits an entry of its own term before it changes the configuration).

### Configuration

- A **configuration** is the set of **voters**, which vote and count for majorities, and the set of **learners**, which receive the log but neither vote nor count.
- Configurations travel in the log as special entries. A node uses the latest configuration in its log, **whether or not it is committed**, from the moment it appends it. If that entry is later removed from its log, the node goes back to the previous one.
- Snapshots also store the configuration as of their last entry.
- The cluster starts with nodes 1, 2 and 3 as voters, written in their initial state. Nodes with higher ids are started only when they join; a node that joins starts with an empty disk and learns everything from the leader.

### Changes, one at a time

- A change is requested from the leader, like a client operation: **add** a node or **remove** a node. A node that is not the leader answers **not leader**, with a hint when it has one.
- The leader refuses (answers **busy**) while a configuration entry of its log is not yet committed, and until it has committed an entry of its current term.
- **Adding** a node takes two configuration entries:
  1. the node becomes a learner; the leader sends it entries, or its snapshot;
  2. once the learner holds every entry the leader had committed when it was added (thesis section 4.2.1, simplified to one round), the leader makes it a voter.
  The request is answered when the second entry commits.
- **Removing** a node, voter or learner, takes one configuration entry, and the request is answered when it commits.
- An added node needs an id higher than that of every node that was ever a member. Configurations also carry the highest id used so far, and the leader refuses any other.
- The cluster never has fewer than 3 or more than 5 voters: the leader refuses a change that would leave that range.

### A removed leader

A leader that removes itself keeps leading until that entry commits, without counting itself in the majority. It then steps down and stops; the remaining voters elect a new leader (thesis section 4.2.2).

### Removed nodes

- Once a node is removed, the simulator stops it and wipes its disk. **Its id is never used again**: a machine that comes back joins as a new node, with a new id.
  - Why: with its old id and an empty disk, it would have forgotten the votes it gave and the entries it said it had stored, while a member that missed its removal still counted it. With a network split, two leaders could both acknowledge writes, or an old leader could serve a stale read. The first version of this spec allowed it; the review of part 1 found the problem.
- A removed node may not hear that it was removed: until the simulator stops it, it may time out and ask for votes. To keep it from disrupting the cluster, a node that has heard from a leader of its current term within the minimum election timeout (150 ms) **ignores requests for votes**: it does not raise its term and does not answer (thesis section 4.2.3).

### Simulator

- Membership changes are a new kind of fault, chosen at random by the seed like crashes and network splits: about once a second, the simulator asks the node it believes to be the leader to add a new node, with the next unused id, or to remove a member, chosen at random. It waits for the answer, or for a timeout, before asking for another change.
- Clients send requests only to nodes the simulator believes to be members.
- The trace header still lists every node that can exist in the run. With membership changes on, those are nodes 1 to 3 and one new id for each simulated second; once the simulator has used them all, it only removes nodes.
- The simulator never starts an empty disk under an id that was used before. The leader's refusal alone is not enough: the empty node would already answer members that missed its removal.
- Naive replication does not support membership changes; its runs keep a fixed cluster.

### Traces

The [trace format](../trace-format.md) goes to **version 4**:

- new kind `configuration_changed`: `node`, `index`, `voters` and `learners`, when a node starts to use a new configuration;
- new kind `node_removed`: the simulator stops a removed node and wipes its disk.

The visualizer draws voters, learners and nodes outside the cluster differently, and lists the new events.

## Oracle

The maintainer owns these; agents may not weaken them.

1. **Raft stays linearizable while members change:** with default settings, faults and membership changes, the linearizability checker reports no violation for any seed from 0 to 999, and also with a client timeout of 20 ms.
2. **Changes happen:** across seeds 0 to 999, in at least 100 runs each:
   - a node is added and becomes a voter;
   - a voter is removed;
   - the leader removes itself;
   - the cluster reaches 5 voters, and later goes back to 3.
3. **One change at a time:** in every run, every configuration that a node starts to use differs from the previous one it used by a single node, and has between 3 and 5 voters. Two cases have no such previous one: the first configuration of a node that joins, and one that comes with a snapshot, which may skip several changes. The one in a snapshot must be exactly the configuration committed as of the snapshot's last entry. A node that joined and has not applied a configuration yet may go back to knowing no members; the next one it gets then counts as its first.
4. **Removed nodes do not disrupt:** with faults off, no node raises its term because of a request for votes from a node that is not a voter in the configuration it is using.
5. **Progress:** with faults off and membership changes on, at least 99% of the operations sent get an answer.
6. **The 2015 correction holds:** a scripted test drives a new leader that has not yet committed an entry of its term; it refuses a change until it has.
7. **Earlier oracles still hold:** oracles 1 to 8 of milestone 5a and 1 to 5 of milestone 4, unchanged (with membership changes off where they assume fixed members).
8. **Determinism:** the Raft reference trace for seed 42 is regenerated for trace version 4 and reproduced natively and in WebAssembly.

## Known limits

- Only one change at a time; no joint consensus.
- The learner catches up in a single round: a node far behind on a busy cluster may become a voter while still a little behind.
- A node that was removed can come back only with an empty disk and a new id.

## Out of scope

Joint consensus; leadership transfer; pre-vote; changing several nodes at once; adding a node with its old disk; clients that discover members on their own; sharding.

## Plan

Three pull requests, each working on its own:

1. **Raft:** configuration entries, learners, one change at a time, a removed leader stepping down, ignoring requests for votes; scripted scenarios, including oracle 6. The simulator does not change members yet.
2. **Simulator:** membership changes as faults, clients that follow the members, trace version 4. Oracles 1 to 5, 7 and the native part of 8.
3. **Browser:** voters, learners and nodes outside the cluster in the visualizer, the new events, the WebAssembly part of oracle 8.

## Done when

- [x] The oracle above is implemented and passes in CI.
- [x] The demo works by hand in the visualizer.
- [x] The issues for this milestone are closed by pull requests that went through the review flow.

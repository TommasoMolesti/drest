# Agent log

Mistakes made by agents and caught by CI, review or the simulator, newest first. The process is part of the result ([ADR 2](adr/0002-humans-own-specs-agents-own-code.md)).

Each entry:

```markdown
## YYYY-MM-DD: short title

- **What went wrong:**
- **How it was caught:** CI, review, simulator (seed), or the maintainer
- **Fix:** link to the pull request
- **Rule changed:** what changed in AGENTS.md, review.md or the oracles, if anything
```


## 2026-12-22: two wrong explanations in the guided tour

- **What went wrong:** in #48 the author agent wrote that an entry stored by a majority is committed, and that a leader followed by a majority has current data. Both leave out a condition: the entry must be of the leader's own term, and a new leader must first commit one. The code and `docs/architecture.md` were right; the tour simplified them until they were false, and its own stop 3 contradicted the first.
- **How it was caught:** review of #48 by the reviewer agent, which compared each claim with the code and found the second case in a run that the tour itself uses.
- **Fix:** #48 states both conditions, and stop 5 shows the case in that run.
- **Rule changed:** none. Lesson: a simplification may leave something out only if it says so.

## 2026-12-22: the visualizer called a removed leader "leaving"

- **What went wrong:** in #47 the author agent labelled every leader outside the cluster "leader, leaving". That is right for a leader that removes itself, and wrong for one of an older term that the others removed without its knowledge. Seed 17, the run the documents recommend, shows the wrong case first. The author had looked at that run in the browser at a few chosen moments, and the label was in the drawing code, which has no tests.
- **How it was caught:** review of #47 by the reviewer agent.
- **Fix:** #47 tells the two apart, and the text under a node is computed outside the drawing code, with tests for both cases.
- **Rule changed:** none. Lesson: watch the recommended run from start to end, not only at the moments it was chosen for.

## 2026-12-22: a check of the members that did not look everywhere

- **What went wrong:** in #45 the author agent added a check on the members nodes use, and it skipped two cases. Raft reported the members of a leader's snapshot only when they differed from those the node used, so a snapshot that wrongly held the old ones went unseen. And an empty configuration, allowed because a node that joins knows no members, was accepted from any node, so a voter could forget them all. The check also took its limits, 3 and 5 voters, from the code it judges.
- **How it was caught:** review of #45 by the reviewer agent, which put in one bug for each case. With faults, 199 of 729 affected runs reported nothing in the first case, and 627 of 721 in the second. The author's 18 bugs did not include either.
- **Fix:** #45 checks every snapshot a node saves or installs, accepts an empty configuration only from a node that joined and has not applied one yet, and states the limits itself.
- **Rule changed:** none. Lesson: when a check makes an exception, put in a bug that hides behind the exception.

## 2026-12-22: removed nodes that come back, and snapshots without members

- **What went wrong:** in #43 the author agent implemented the spec of milestone 5b as written: a removed node could be added again with the same id and an empty disk. It had forgotten its votes and its log, but a member that missed its removal still counted it. With a network split, two leaders could both acknowledge writes, or an old leader could serve a stale read. The spec was wrong too: an agent had drafted it. Separately, a node that had just joined could save a snapshot with no members, and pass it on once it led.
- **How it was caught:** review of #43 by the reviewer agent, which wrote a randomized test that drives the nodes with message loss, crashes and membership changes: with ids used again it found violations within 2,000 seeds; without, none in 15,000. The author's hand-written scenarios covered only the cases the author had thought of.
- **Fix:** #43 refuses an id that was already used, as the maintainer decided, and takes no snapshot before the node knows the members. The spec changes in its own pull request.
- **Rule changed:** none. Lesson: a protocol change needs random faults before it is trusted, not only scenarios; the simulator gets them in #39.

## 2026-12-22: the Raft log trusted a damaged record length

- **What went wrong:** in #26 the author agent gave the records of `raft.log` a checksum of the payload but none of the header, although the write-ahead log of the LSM-tree already had one for this very reason. A damaged length that pointed past the end of the file was taken for an interrupted write: the node opened without that record and all those after it, acknowledged entries and its vote included, and reported nothing. A tail of zero bytes, which some file systems leave after a power failure, was reported as corruption instead. The file's own documentation promised the opposite of both.
- **How it was caught:** an agent reading the code to write `docs/architecture.md`. The review of #26 missed it, and no test could see it: the simulator never damages disks, and the only corruption test flipped one byte of a payload.
- **Fix:** #42 (issue #41) adds the header checksum and the zero-tail rule, with tests that flip every byte before the last record and every byte of its header.
- **Rule changed:** none. Lesson: a second file format with the same job starts from the first one's format and tests, and a corruption test flips every byte, not one.

## 2026-12-21: a milestone called done before its demo was checked

- **What went wrong:** in #37 the author agent changed the README status to "milestone 5a is done", although the spec's "Done when" asks for the demo to work by hand in the visualizer and nobody had looked at the page: the in-app browser needed an approval that could not be given over Remote Control. The same pull request's demo test checked only that some reads were answered and some read heartbeats sent, which a Raft that still put reads in the log would also pass.
- **How it was caught:** review of #37 by the reviewer agent.
- **Fix:** #37 says the milestone waits for its demo to be checked by hand, and the test now requires reads answered with no log entry applied between their request and their answer.
- **Rule changed:** none. Lesson: a status line repeats the spec's "Done when" list, so it can say done only when every item is ticked, the manual ones included.

## 2026-12-21: a read round from before a restart could confirm a new read

- **What went wrong:** in #36 the author agent numbered the leader's rounds of read heartbeats with a counter kept in memory, which starts again from 0 when a node restarts, and let a follower answer a heartbeat of an older term with its own, newer term and the old round. A leader that crashed, restarted and won a later term could take a delayed answer to a round sent before the crash as an answer to its new round of the same number, and serve a stale read. A round that the network lost was also never sent again, so a read could wait until another read came.
- **How it was caught:** review of #36 by the reviewer agent, with scripted tests. Random runs did not catch it: oracle 1 passed, since it needs a crash and two long delays.
- **Fix:** #36 makes a follower answer a heartbeat of an older term with round 0, which confirms nothing, and sends the latest round again with every heartbeat while reads wait; scripted tests cover both.
- **Rule changed:** none. Lesson: a number that identifies a request in memory must be tied to the term, or to something that survives a restart, before an answer to it can count as proof.

## 2026-12-21: snapshots quietly weakened the applied-at-most-once check

- **What went wrong:** in #35 the author agent added snapshots but left the simulator's at-most-once check (`crates/drest-sim/src/checks.rs`) as it was. On a restart the check forgets what the node applied, which was right while nodes rebuilt their state machine from an empty one. A node that restarts from a snapshot, or installs the leader's, still holds the operations the snapshot covers, but the check no longer knew them, so a node applying one of them again went unreported. The check's code was unchanged, but it caught less, against oracle 7. The same pull request also let a log that starts after index 0 open without its snapshot file, as an empty state machine, instead of failing as corruption.
- **How it was caught:** review of #35 by the reviewer agent. It dropped the client sessions from restored snapshots: duplicates skipped fell, yet with the default timeout no seed reported a violation. Afterwards, 22 of seeds 0–999 report one.
- **Fix:** #35 tells the check which operations took effect up to a loaded or installed snapshot, and `DurableState::open` refuses a cut log with no snapshot, or with a snapshot of another term at the same index.
- **Rule changed:** none. Lesson: a change to what a node keeps across restarts must be followed into every check that models that state, not only into the node.

## 2026-12-21: a test store called correct applied retried operations twice

- **What went wrong:** in milestone 3 an agent wrote `Slow`, a test store in `crates/drest-sim/tests/simulation.rs` described as "a correct store that answers slowly". It applied every request it received, so a client's retry of an operation already applied took effect a second time: a retried delete answered that the key did not exist. The lost-write check never noticed, so the test passed for a week (it was added on 2026-12-14).
- **How it was caught:** the linearizability checker of #28, on its first full run: seed 0 of that test was not linearizable. The reviewer of the checker's pull request then asked for the fix to go in its own pull request, as AGENTS.md requires for changes to the maintainer's tests.
- **Fix:** a separate pull request, merged before the checker because the test is an oracle the maintainer owns, makes `Slow` remember each client operation's answer and give it again to a retry, as Raft's sessions do; the test's assertions are unchanged.
- **Rule changed:** none. Lesson: a test double that claims to be correct should be checked by the strictest checker available, not only by the one in place when it was written.

## 2026-12-21: oracles 3 and 5 measured something close to, but not, what they ask

- **What went wrong:** in #26 the author agent measured oracle 5 by counting every node that still believed it was the leader, so a deposed leader that had not yet heard of a newer term could be counted too, and one partition could count twice. Oracle 3 was measured by operations answered after a client timeout, which does not show that a retried copy reached the log and was stopped by its session.
- **How it was caught:** review of #26 by the reviewer agent. The margins were large, so no result was wrong, but the numbers did not measure what the spec says.
- **Fix:** #26 counts only the leader of the highest term, and adds a count of applied entries whose operation sessions had already applied; oracle 3 now requires both measures in at least 100 runs.
- **Rule changed:** none. Lesson: a stat that backs an oracle should count exactly the event the oracle names, not a proxy for it.

## 2026-12-21: restart rule of a safety check not tested through a run

- **What went wrong:** in #25 the author agent added the "at most once" check, which forgets a node's applied operations when it restarts, because a restarted node rebuilds its state machine by applying its log again. Only the checker's own unit test covered the rule; the simulator's call to it on restart had no test, and deleting it left the whole suite green. With Raft in part 2, every restart would then have raised a false "operation applied twice".
- **How it was caught:** review of #25 by the reviewer agent, which deleted the call and saw no test fail.
- **Fix:** #25 adds a whole-run test with faults in which every node applies its first log entry again at each start; with the call removed, it fails.
- **Rule changed:** none. Lesson: a rule of a checker that depends on simulator events (restarts, crashes) needs a whole-run test, not only a unit test.

## 2026-12-14: acknowledged writes lost after a process death

- **What went wrong:** in #12 the author agent synced the directory only when `open` created the log, and synced the log only when `open` cut off a torn tail. A process that died at the wrong moment left either a log whose name was not durable, or an unacknowledged write sitting in the operating system's cache. The next `open` acknowledged or served those writes, and a later power failure could erase them.
- **How it was caught:** the reviewer agent found the missing directory sync by reading the code. The crash oracle could not see it, because it only simulated power failures between operations. Once the oracle also simulated process deaths and failures inside `open`, it found the second bug, the unsynced replay, within a fraction of a second.
- **Fix:** #12 syncs the directory and every replayed log on each `open`, and extends the crash oracle; with either fix reverted, the oracle now fails.
- **Rule changed:** none in `AGENTS.md`. Lesson for the oracles of later milestones: model every kind of crash (process and machine), and inject failures into recovery as well as into normal operation.

## 2026-12-14: minimum Rust version and client escapes out of step

- **What went wrong:** in #8 the author agent used let chains (stable since Rust 1.88) while declaring `rust-version = "1.85"`, and printed values with Rust's debug escaping, which the client's own parser did not accept, so a printed value pasted back stored different bytes. It also let one line of invalid UTF-8 end the whole session, and designed `Storage::get` with `&self`, which a stateful disk engine would have had to work around.
- **How it was caught:** review of #8 by the reviewer agent (four minor findings).
- **Fix:** #8 raises `rust-version` to 1.88, makes `get` take `&mut self`, prints only escapes the parser accepts (with a round-trip test), and reports invalid UTF-8 as an error line.
- **Rule changed:** none. CI builds only on stable, so the minimum version is not checked automatically; worth a CI job if it happens again.

## 2026-12-14: visualizer logic shipped without tests

- **What went wrong:** the author agent added the trace parser and replay logic of the visualizer with no automated tests, against the rule in `AGENTS.md`. Without tests, two edge cases went unnoticed: messages still in flight at the end of a trace were not drawn, and a restarted node kept the role it had before crashing.
- **How it was caught:** review of #5 by the reviewer agent (four minor findings).
- **Fix:** #5 adds Vitest tests for parsing and replay, runs them in CI, and fixes both edge cases; the trace format now states that restarted nodes are followers and that message ids and client request ids are counted separately.
- **Rule changed:** none; the existing rule was not followed. Issues for logic now name the tests in their oracle.

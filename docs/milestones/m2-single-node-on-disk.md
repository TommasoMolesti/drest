# Milestone 2: Single node, on disk

**Status:** approved on 2026-12-14, in progress.

## Goal

The single node of milestone 1 keeps its data on disk with an LSM-tree, so that data survives a restart and a crash. The demo: kill the process in the middle of writes, start it again, and every write it had confirmed is still there.

## Design

```text
put/delete ──▶ write-ahead log (synced) ──▶ memtable ──full──▶ SSTable ──▶ compaction
get ─────────▶ memtable ──▶ SSTables, newest first (Bloom filter skips most)
```

The engine is `LsmStorage` in `drest-storage`. It implements the `Storage` trait of milestone 1 unchanged, so the state machine and the client do not change.

### Disk interface

- All file access goes through a `Disk` trait (create, append, read, sync, rename, delete, list), as `AGENTS.md` requires for I/O.
- `FsDisk` uses the real file system; `MemDisk` keeps files in memory and can **crash**: it throws away everything written since the last sync of each file, and can also keep a random prefix of those unsynced bytes, as a real disk may. Milestone 3 builds the simulated disk on top of `MemDisk`.

### Write-ahead log (WAL)

- Every `put` and `delete` is appended to the log as a record with a length and a CRC32 checksum, and the log is **synced before the call returns**. A write that returned is durable.
- On start, the engine replays the log. A last record that is incomplete or has a wrong checksum is a write that never returned: it is dropped and the log is cut there. A bad record that is *not* the last one is corruption: start fails with an error instead of guessing.

### Memtable

- Recent writes, in a `BTreeMap` in memory. A delete is stored as a **tombstone**, a marker that hides older values of the key in SSTables.
- When the memtable passes 4 MiB, it is written out as an SSTable and a new log is started.

### SSTables

- Immutable sorted files: data blocks of about 4 KiB, an index of the first key of each block, a Bloom filter (about 1% false positives) and a footer with checksums.
- A read checks the memtable, then the SSTables from newest to oldest, and stops at the first value or tombstone.
- A **manifest** file lists the live SSTables. It is replaced atomically (write a new file, sync, rename), so after a crash the engine sees either the old list or the new one, never half.

### Compaction

- When there are 4 or more SSTables, they are merged into one: only the newest version of each key survives, and tombstones are dropped, since nothing older remains. The old files are deleted after the new manifest is in place.
- Compaction runs inside the call that triggered it, with no background threads (determinism rules).

### Command-line client

- `drest --data-dir <path>` opens or creates a database in that directory; without the flag, the client keeps the in-memory behaviour of milestone 1.

## Oracle

The maintainer owns these; agents may not weaken them.

1. **Storage model test:** the milestone 1 model test, run against `LsmStorage` on `MemDisk` with a small memtable limit (a few KiB) so that flushes and compactions happen often. Responses and final contents must match the `BTreeMap` reference.
2. **Crash test:** random sequences of commands on `MemDisk`, with crashes at random points (including inside a flush or a compaction) and a restart after each. After every restart, the contents must equal the reference applied to **every write that returned**. The one write in progress at the crash may be present or absent, but nothing else may differ. Thousands of sequences per CI run.
3. **Corruption test:** flipping a byte in the middle of the log or of an SSTable makes start fail with an error; it never returns wrong data silently.
4. **Process crash test (the demo):** an integration test starts `drest --data-dir`, writes keys, kills the process with `SIGKILL` (Linux and macOS only), starts it again and reads back every write it had confirmed.

## Known limits

- A bad record header followed only by zero bytes up to the end of the log is treated as a write interrupted by a crash, since some file systems leave such a zero fill after a power failure. If the medium instead zeroed out several acknowledged records starting exactly at a record boundary, they would be dropped without an error. This is unlikely and cannot be told apart from a zero fill with this log format.

## Out of scope

Range scans, snapshots of the state, multiple compaction levels, compression, background threads, tuning for speed.

## Plan

Three pull requests, each working on its own:

1. **Disk and log:** `Disk`, `FsDisk`, `MemDisk` with crashes, the write-ahead log, a memtable that is never flushed, the `--data-dir` flag. Data already survives crashes; oracles 1 to 4 apply to the log.
2. **SSTables:** flush, SSTable format, Bloom filter, manifest.
3. **Compaction and demo:** compaction, the full crash test with crashes during flush and compaction.

## Done when

- [ ] The oracle above is implemented and passes in CI.
- [ ] The demo works by hand: write, kill, restart, read.
- [ ] The issue for this milestone is closed by pull requests that went through the review flow.

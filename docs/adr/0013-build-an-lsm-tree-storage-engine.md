# 13. Build an LSM-tree storage engine

Date: 2026-12-22

## Status

Accepted

## Context

A node that keeps its data on disk needs a storage engine. Drest has had its own LSM-tree since milestone 2, but the reasons were never written down. This record adds them afterwards.

Options:

- **an existing library such as RocksDB:** proven and fast, but the storage would not be part of what Drest builds;
- **a B-tree:** changes pages in place, so a crash in the middle of a change needs extra care to repair;
- **an LSM-tree:** appends to a log and writes files that never change afterwards.

## Decision

Drest builds its own LSM-tree, for three reasons given by the maintainer:

- **Building the storage was part of the goal**, not only the replication on top of it.
- **Crashes are easier to handle and to test** with immutable files and an append-only log than with pages changed in place.
- **It is the design of well-known systems** such as RocksDB, LevelDB and Cassandra.

## Consequences

- Drest is responsible for the durability of its own files, so the engine needs strict crash and corruption tests (milestone 2, oracles 2 and 3).
- A read may look in several files; Bloom filters and compaction keep that number low.
- Compaction rewrites data already written. It runs inside the write that triggers it, so that write is slow.

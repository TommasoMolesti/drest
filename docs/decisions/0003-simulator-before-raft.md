# 0003: Deterministic simulator before Raft

- **Date:** 2026-12-12
- **Status:** Accepted

## Context

Bugs in consensus code appear only under rare interleavings of failures (a leader crashing exactly while the network splits). Ordinary tests almost never hit them, and when they do, the failure cannot be reproduced.

## Decision

Build the deterministic simulator (milestone 3) before any Raft code (milestone 4). From milestone 0, all code respects the determinism rules in `AGENTS.md` (time, randomness, threads and I/O behind replaceable interfaces), so that nothing has to be rewritten when the simulator arrives.

## Rejected

- **Raft first, simulator later:** agents would write consensus code with no strict referee, and the code would then have to be retrofitted for determinism.
- **Testing on real processes and networks only (Jepsen style):** useful later as a complement, but slow and not reproducible.

# 4. Build the deterministic simulator before Raft

Date: 2026-12-12

## Status

Accepted

## Context

Bugs in consensus code appear only under rare interleavings of failures, such as a leader crashing exactly while the network splits. Ordinary tests almost never hit them, and when they do, the failure cannot be reproduced.

Options considered:

- Raft first and the simulator later, which leaves agents writing consensus code with no strict referee and forces a retrofit for determinism;
- testing only on real processes and networks (Jepsen style), which is useful later as a complement but slow and not reproducible;
- the simulator first.

## Decision

We will build the deterministic simulator (milestone 3) before any Raft code (milestone 4). From milestone 0, all code keeps time, randomness, threads and I/O behind interfaces the simulator can replace.

## Consequences

- No Raft code exists for the first three milestones.
- Every bug the simulator finds comes with a seed that replays it exactly.
- The determinism rules apply from day one, even when they look unnecessary.

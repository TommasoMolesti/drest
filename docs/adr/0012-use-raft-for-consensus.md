# 12. Use Raft for consensus

Date: 2026-12-22

## Status

Accepted

## Context

A replicated store needs a consensus algorithm, so that its nodes agree on one order of operations even when some of them fail. Drest has used Raft since milestone 4, and the roadmap named it from the start, but the reasons were never written down. This record adds them afterwards.

Other algorithms solve the same problem, among them Multi-Paxos and Viewstamped Replication. No detailed comparison was made at the time.

## Decision

Drest uses Raft, for two reasons given by the maintainer:

- **It is the de facto standard.** Known systems such as etcd and CockroachDB use it, so an engineer who opens this repository recognizes the design.
- **Understanding it was one of the goals of the project.**

The implementation follows the extended Raft paper, with client sessions and ReadIndex from Ongaro's thesis.

## Consequences

- The specs can point to published descriptions of each rule, and a review can compare the code with them.
- All writes go through one leader, so adding nodes makes the cluster more tolerant to failures, not faster at writing.
- The cluster answers nothing without a majority of its nodes.

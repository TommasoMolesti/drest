# 6. Name the project Drest

Date: 2026-12-12

## Status

Accepted

## Context

The project needs a short name that is free on crates.io and does not clash with a known project in databases or distributed systems.

Options considered:

- **Flock:** clashes with FlockDB (Twitter's distributed database), a Go Raft library named flock and the Unix `flock` file lock;
- **Cairn:** clashes with CairnDB, a small database on PyPI;
- **Drest:** free on crates.io on 2026-12-12; the name appears only in a few old, small REST libraries (PHP, Python, Node).

## Decision

The project is called **Drest**, from *Deterministic REplicated STore*. It is written like Redis (*REmote DIctionary Server*): "Drest" in prose, `drest` for crates and the command line, "DREST" only when spelling out the acronym.

## Consequences

- Crates are named `drest` and `drest-*`.
- Some people may first read the name as "D-REST"; the README explains the acronym.

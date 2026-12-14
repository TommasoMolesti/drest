# 11. Encode simulation traces as JSON Lines

Date: 2026-12-14

## Status

Accepted

## Context

A trace records what happened during a simulation run, event by event. It is the contract between the simulator, which writes it, and the visualizer and humans, who read it (ADR 5).

Options considered:

- a binary format: compact and fast, but unreadable without tools;
- one JSON document: readable, but must be loaded whole and cannot be streamed;
- JSON Lines: one JSON object per line, readable, streamable, easy to diff and to process with standard tools.

## Decision

Traces are JSON Lines files (`.jsonl`). The first line is a header with the format name and version; every following line is one event. The format is specified in [`docs/trace-format.md`](../trace-format.md) and versioned from version 0.

## Consequences

- Traces can be read with any text editor, `jq` or `grep`, and diffed in pull requests.
- Long simulations produce large files; if this becomes a problem, compression or a binary encoding can be added by a later ADR without changing the event model.

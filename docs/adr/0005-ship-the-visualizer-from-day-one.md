# 5. Ship the visualizer from day one

Date: 2026-12-12

## Status

Accepted

## Context

A distributed key-value store is hard to show: its value is invisible unless you can watch it fail and recover. If the visualizer came only at the end, the trace format would be shaped by the simulator alone, and debugging would lose a useful tool for the whole project.

## Decision

The web visualizer is part of the project from milestone 0. The trace format, the contract between simulator and visualizer, is defined in milestone 0. The visualizer first replays sample traces and, from milestone 3, runs the real simulator compiled to WebAssembly.

## Consequences

- Milestone 0 includes front-end work before any storage code exists.
- Changes to the trace format must keep the visualizer working, so the format is versioned from the start.

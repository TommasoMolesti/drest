# 0004: Visualizer from day one

- **Date:** 2026-12-12
- **Status:** Accepted

## Context

A distributed key-value store is hard to show. Its value is invisible unless you can watch it fail and recover.

## Decision

The web visualizer is part of the project from milestone 0, not an extra at the end. The trace format (the contract between simulator and visualizer) is defined in milestone 0; the visualizer first replays sample traces and, from milestone 3, runs the real simulator compiled to WebAssembly.

## Rejected

- **Visualizer as a final showcase only:** the trace format would be shaped by the simulator alone, and debugging would lose a powerful tool for the whole project.

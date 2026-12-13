# 3. Use Rust

Date: 2026-12-12

## Status

Accepted

## Context

Since nobody reads the code (ADR 2), the language is chosen only for the quality of the result.

Options considered:

- **Go:** the language of etcd, but its runtime scheduler and randomized map order make deterministic simulation harder, and its WebAssembly output is heavy;
- **Java:** the easiest language for the maintainer to read, which no longer matters; threads and garbage collection make determinism harder and WebAssembly is not a natural target;
- **Rust:** compiles to WebAssembly, has no garbage collector or hidden scheduler, and much prior work on Raft and deterministic simulation testing is written in it.

## Decision

We will use Rust for the store and the simulator, and TypeScript for the visualizer interface.

## Consequences

- The visualizer can run the real simulator in the browser, compiled to WebAssembly.
- The compiler rejects data races, null values and unhandled cases before any test runs, catching a class of agent mistakes for free.
- The maintainer cannot explain the code line by line; the project is presented as designed and orchestrated, not hand-written.

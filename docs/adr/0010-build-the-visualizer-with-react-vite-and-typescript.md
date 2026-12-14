# 10. Build the visualizer with React, Vite and TypeScript

Date: 2026-12-14

## Status

Accepted

## Context

The visualizer (ADR 5) replays simulation traces and, from milestone 3, drives the simulator compiled to WebAssembly. It needs a small interface (node view, timeline, play, pause, step, seed input) and must build as a static site that can be published on GitHub Pages.

Options considered:

- plain TypeScript with no framework: fewest dependencies, but every control and state update is written by hand;
- Svelte: small and pleasant, but less common;
- React: the most widely used choice, with the largest pool of examples and contributors.

## Decision

The visualizer lives in `web/` and is a React application written in TypeScript and built with Vite, starting from Vite's official `react-ts` template. Drawing uses SVG. From milestone 3, the Rust simulator is exposed to it through `wasm-bindgen` and built with `wasm-pack`.

## Consequences

- The visualizer is a standard static site: `npm ci && npm run build` produces `web/dist/`, publishable on GitHub Pages.
- Node.js is a development dependency of the repository; the Dev Container already provides it.
- SVG is enough for a handful of nodes; if large clusters ever make it slow, switching the drawing layer to canvas does not change the rest.

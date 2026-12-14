# Milestone 0: Workshop

**Status:** done on 2026-12-14.

## Goal

Build the place where agents work before they build anything else: rules they follow, a path from issue to merged change, a CI that says no, and the first version of the contract between the simulator and the visualizer.

At the end of this milestone, Drest still stores nothing. What exists is a workshop where an agent can take an issue and deliver a checked change without a human reading the code.

## Deliverables

### 1. Agent guidelines

- [x] `AGENTS.md` at the root: the rules every agent follows. `CLAUDE.md` only points to it.
- [x] Standards rule: always use the most common convention of the ecosystem (Cargo layout, rustfmt and clippy defaults, Conventional Commits, Nygard ADRs, GitHub templates) unless an ADR explains why not.
- [x] Ownership rule: the human owns `docs/` (specs, decisions, invariants) and the oracles; agents may propose changes there only in a separate PR that the human approves.
- [x] Determinism rules, enforced from day one even before the simulator exists:
  - no wall-clock time (`std::time::SystemTime`, `Instant`) outside a `Clock` interface;
  - no threads, async runtimes or OS randomness outside interfaces the simulator can replace;
  - no iteration over `HashMap`/`HashSet` where order can leak into behaviour (use `BTreeMap` or a seeded hasher);
  - all I/O (network, disk) goes through traits.
- [x] Code rules: `cargo fmt`, `cargo clippy -- -D warnings`, no `unsafe` without a decision record, every change ships with tests.
- [x] Commit rules: Conventional Commits in English (`feat:`, `fix:`, `docs:`, `test:`, `chore:`, `refactor:`, `ci:`), optional scope such as `feat(storage):`.
- [x] Agent log rule: when an agent's mistake is caught by CI, review or the simulator, it is recorded in `docs/agent-log.md` (what went wrong, how it was caught, what rule changed).

### 2. Issue-to-merge workflow

- [x] Issue template with: context, specification, acceptance criteria, oracle (which test or invariant proves it), out of scope.
- [x] Pull request template with: summary in plain language, how it was tested, link to the issue, risks.
- [x] Flow written down in `docs/workflow.md`: issue → agent branch → PR → CI → reviewer agent → fixes until the review passes → human merge ([ADR 8](../adr/0008-agents-review-before-the-human-merges.md)).
- [x] Reviewer agent instructions: what to check (issue, ADRs, `AGENTS.md`, determinism rules, tests) and how to report findings.
- [x] A first issue closed end to end through the flow, as a test of the flow itself: #4, implemented in #5 with two review rounds.

### 3. Repository skeleton

- [x] Cargo workspace with pinned toolchain (`rust-toolchain.toml`).
- [x] Planned crates (only empty skeletons in this milestone):
  - `drest-core`: key-value state machine and shared types;
  - `drest-storage`: LSM-tree storage engine;
  - `drest-raft`: consensus;
  - `drest-sim`: deterministic simulator and fault injection;
  - `drest-wasm`: WebAssembly bindings for the visualizer.
- [x] `web/`: the visualizer (TypeScript).
- [x] Dev Container (`.devcontainer/devcontainer.json`): Rust, Node, GitHub CLI and the WebAssembly target, so the project opens ready to use in VS Code or GitHub Codespaces without installing anything.

### 3b. Open source essentials

Modern, but only what a serious project actually needs.

- [x] `LICENSE-MIT` and `LICENSE-APACHE` ([ADR 7](../adr/0007-license-under-mit-or-apache-2.md)).
- [x] `license = "MIT OR Apache-2.0"` in every `Cargo.toml` (inherited from the workspace).
- [x] `CONTRIBUTING.md`: short; explains that code is written by agents under the rules in `AGENTS.md`, and how to open an issue or a PR.
- [x] Issue and PR templates in `.github/` (see section 2).
- [x] README badges for CI and license.
- Nothing else until there is a reason (no code of conduct, security policy or changelog before there are users).

### 4. CI

- [x] GitHub Actions on every push and PR: format check, clippy, tests, WebAssembly build, visualizer build.
- [x] `main` protected by the "Protect main" ruleset: no force pushes, no deletion (direct commits stay allowed, [ADR 9](../adr/0009-commit-small-changes-directly-and-group-pull-requests.md)).
- [x] "Require CI" ruleset: pull requests merge only when the Rust and Visualizer jobs pass. Repository admins bypass it, so direct commits ([ADR 9](../adr/0009-commit-small-changes-directly-and-group-pull-requests.md)) still work.
- [x] Only merge commits are allowed on GitHub (no squash, no rebase), so signed commits reach `main` unchanged.
- Later milestones add simulation runs over many seeds; the CI layout leaves room for it.

### 5. Trace format, version 0

The trace is the contract between the simulator and the visualizer. It must be defined before either side grows.

- [x] Specified in [`docs/trace-format.md`](../trace-format.md), encoded as JSON Lines ([ADR 11](../adr/0011-encode-traces-as-json-lines.md)).
- [x] One event per line, each with: simulated time, node id, event kind, payload.
- [x] First event kinds: node started, node crashed, node restarted, message sent, message delivered, message dropped, state changed (follower, candidate, leader), client request, client response.
- [x] Versioned from the start (`"version": 0` in the header), so old traces stay readable.
- [x] A hand-written sample trace in `web/public/traces/` showing an election.

### 6. Visualizer skeleton

- [x] Loads the sample trace and replays it: nodes as circles, messages as moving dots, a timeline with play, pause and step.
- [x] No simulator inside yet: live WebAssembly comes with milestone 3.
- [x] Builds in CI and can be published as a static page.

## Done when

- [x] CI is green on `main` and blocks a deliberately broken PR (#6: formatting error, Rust job failed, merge blocked).
- [x] An agent has taken one issue from the template to a merged PR following `docs/workflow.md` (#4 → #5).
- [x] The visualizer replays the sample trace in a browser.
- [x] The open questions below have an answer or a date.

## Decided

| Question | Answer |
| --- | --- |
| License | MIT or Apache-2.0 ([ADR 7](../adr/0007-license-under-mit-or-apache-2.md)) |
| Who merges | Agents review and fix in a loop; the human merges only after the review passes ([ADR 8](../adr/0008-agents-review-before-the-human-merges.md)) |
| Where agents run | Claude Code sessions, local when the maintainer is at the computer and cloud for longer work |
| Budget and time | A few hours a week from the maintainer; agents run on a personal Claude subscription with no extra spend, so issues stay small and the pace follows the usage limits |
| Repository visibility | Public from the start: the process is part of the result |
| Visualizer stack | React, Vite and TypeScript, drawing with SVG ([ADR 10](../adr/0010-build-the-visualizer-with-react-vite-and-typescript.md)) |
| Trace encoding | JSON Lines ([ADR 11](../adr/0011-encode-traces-as-json-lines.md)) |

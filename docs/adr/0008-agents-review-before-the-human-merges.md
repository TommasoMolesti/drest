# 8. Agents review pull requests before the human merges

Date: 2026-12-14

## Status

Accepted

## Context

The human maintainer does not read code (ADR 2) and has limited time, but wants to stay in control of what enters `main`.

Options considered:

- the human merges after reading only the pull request summary, with no review step: fast, but nothing checks the code beyond CI;
- agents merge on their own when CI and review pass: fastest, but the human loses control of what enters the project;
- an agent reviews first, problems are fixed in a loop, and the human merges only once the review passes.

## Decision

Every pull request follows this loop:

1. An agent implements the issue and opens a pull request with a plain-language summary.
2. CI must pass.
3. A reviewer agent, in a separate session from the author, reviews the change against the issue, the ADRs and `AGENTS.md`, and comments on what it finds.
4. The author agent fixes the findings; steps 2 and 3 repeat until the review passes.
5. Only then does the human look at the pull request (summary, CI, review outcome) and merge it.

Agents never merge.

## Consequences

- The human's time goes only to pull requests that are already green, never to first drafts.
- Each pull request costs at least two agent sessions; issues are kept small to keep that cost low.
- Review quality depends on the reviewer agent's instructions, which become part of the workshop (milestone 0).

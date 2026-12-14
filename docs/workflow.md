# Workflow

How a change gets from an idea to `main`. Decided in [ADR 8](adr/0008-agents-review-before-the-human-merges.md).

## 1. Issue

Every change starts from an issue written with the **Task** template: context, specification, acceptance criteria, oracle, out of scope. If any of these is missing, the agent asks before writing code.

Issues are small: one pull request should be reviewable in a single agent session.

## 2. Implementation

The author agent:

1. creates a branch named `<type>/<short-description>`, for example `feat/in-memory-store`;
2. implements the issue following [`AGENTS.md`](../AGENTS.md);
3. runs `cargo fmt --all`, `cargo clippy --all-targets -- -D warnings` and `cargo test --all` locally;
4. opens a pull request with the template, linking the issue with `Closes #<number>`.

## 3. CI

GitHub Actions must pass. A pull request with failing CI is not reviewed.

## 4. Review

A reviewer agent, in a separate session from the author, reviews the pull request following [`review.md`](review.md) and posts its findings as a pull request comment ending with a verdict:

- **Changes requested:** the author agent fixes the findings, pushes, and the review runs again after CI passes.
- **Approved:** the pull request is ready for the maintainer.

## 5. Merge

The maintainer reads the summary, checks that CI and review are green, and merges with **squash and merge**, so every pull request becomes one Conventional Commit on `main`. Agents never merge.

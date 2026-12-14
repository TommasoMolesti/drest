# Workflow

How a change gets from an idea to `main`. Decided in [ADR 8](adr/0008-agents-review-before-the-human-merges.md) and [ADR 9](adr/0009-commit-small-changes-directly-and-group-pull-requests.md).

## Direct commits or pull request?

- **Direct commit to `main`:** small changes that do not touch code or oracles (documentation, ADRs, configuration, housekeeping), only when the maintainer asks for them in the session.
- **Pull request:** code, tests, invariants, the simulator, CI, and anything that changes how Drest behaves. The rest of this document describes this path.

## 1. Issue

Every change starts from an issue written with the **Task** template: context, specification, acceptance criteria, oracle, out of scope. If any of these is missing, the agent asks before writing code.

A pull request groups several commits on the same topic, each a meaningful step, but stays reviewable in a single agent session.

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

The maintainer reads the summary, checks that CI and review are green, and merges with **a merge commit**, so every signed commit is kept as it is. Agents never merge.

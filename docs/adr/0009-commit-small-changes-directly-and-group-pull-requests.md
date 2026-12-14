# 9. Commit small changes directly and group related work in one pull request

Date: 2026-12-14

## Status

Accepted

Amends [8. Agents review pull requests before the human merges](0008-agents-review-before-the-human-merges.md)

## Context

ADR 8 sends every change through a pull request. In practice, small documentation and housekeeping changes made with the maintainer present in the session gained nothing from a pull request, and one pull request per commit made the review loop cost more agent sessions than the change itself.

## Decision

- **Direct commits to `main`** are allowed for small changes that do not touch code or oracles (documentation, ADRs, configuration, repository housekeeping), when the maintainer asks for them in the same session.
- **Pull requests** remain required for code, tests, invariants, the simulator, CI and anything that changes how Drest behaves. They follow the review loop of ADR 8.
- A pull request groups **several commits on the same topic**, each a meaningful step, instead of one pull request per commit.
- Pull requests are merged with **a merge commit**, so the individual signed commits are kept as they are.

## Consequences

- Fewer pull requests, each larger and worth the cost of a review.
- `main` contains both direct commits and merge commits; history is less linear but every commit keeps its own signature and sign-off.
- The "agents never merge" rule still holds: direct commits happen only on the maintainer's request.

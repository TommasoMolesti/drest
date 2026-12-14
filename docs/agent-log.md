# Agent log

Mistakes made by agents and caught by CI, review or the simulator, newest first. The process is part of the result ([ADR 2](adr/0002-humans-own-specs-agents-own-code.md)).

Each entry:

```markdown
## YYYY-MM-DD: short title

- **What went wrong:**
- **How it was caught:** CI, review, simulator (seed), or the maintainer
- **Fix:** link to the pull request
- **Rule changed:** what changed in AGENTS.md, review.md or the oracles, if anything
```

## 2026-12-14: visualizer logic shipped without tests

- **What went wrong:** the author agent added the trace parser and replay logic of the visualizer with no automated tests, against the rule in `AGENTS.md`. Without tests, two edge cases went unnoticed: messages still in flight at the end of a trace were not drawn, and a restarted node kept the role it had before crashing.
- **How it was caught:** review of #5 by the reviewer agent (four minor findings).
- **Fix:** #5 adds Vitest tests for parsing and replay, runs them in CI, and fixes both edge cases; the trace format now states that restarted nodes are followers and that message ids and client request ids are counted separately.
- **Rule changed:** none; the existing rule was not followed. Issues for logic now name the tests in their oracle.

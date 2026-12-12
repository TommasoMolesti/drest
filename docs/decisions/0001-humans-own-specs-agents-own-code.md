# 0001: Humans own specs and oracles, agents own the code

- **Date:** 2026-12-12
- **Status:** Accepted

## Context

Drest is written entirely by LLM agents. The human maintainer does not write or read the implementation. Agent-written code that nobody can judge is not evidence of anything: it may look right and be wrong.

## Decision

- The human owns the specifications, the architecture decisions, the invariants and the oracles (tests, simulator checks) that decide what "correct" means.
- Agents own the implementation and may propose changes to specs or oracles only in separate PRs that the human approves.
- Correctness is decided by the oracles, not by reading the code.
- Agent mistakes are recorded in `docs/agent-log.md`: the process is part of the result.

## Rejected

- **Human reviews every line:** defeats the purpose of the experiment and does not scale.
- **Agents also own the tests:** an agent that writes both the code and its referee can make them agree while both are wrong.

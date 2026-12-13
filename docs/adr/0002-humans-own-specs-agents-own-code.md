# 2. Humans own specs and oracles, agents own the code

Date: 2026-12-12

## Status

Accepted

## Context

Drest is written entirely by LLM agents. The human maintainer does not write or read the implementation. Agent-written code that nobody can judge is not evidence of anything: it may look right and be wrong.

Options considered:

- the human reviews every line, which defeats the purpose of the experiment and does not scale;
- agents also own the tests, but an agent that writes both the code and its referee can make them agree while both are wrong;
- the human owns what "correct" means and agents own everything else.

## Decision

- The human owns the specifications, the architecture decisions, the invariants and the oracles (tests, simulator checks) that decide what "correct" means.
- Agents own the implementation and may propose changes to specs or oracles only in separate pull requests that the human approves.
- Correctness is decided by the oracles, not by reading the code.
- Agent mistakes are recorded in `docs/agent-log.md`: the process is part of the result.

## Consequences

- The quality of Drest depends on the quality of the oracles, so they get the most human attention.
- Bugs that no oracle can detect can go unnoticed; the deterministic simulator (ADR 4) exists to make that space as small as possible.
- Every pull request needs a plain-language summary, since it is the only part of a change the human reads.

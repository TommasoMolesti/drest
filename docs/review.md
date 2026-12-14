# Review instructions

Instructions for the reviewer agent. The reviewer works in a separate session from the author and has not seen how the change was written.

## Before reviewing

Read the linked issue, [`AGENTS.md`](../AGENTS.md) and the ADRs the change touches. Do not review if CI is failing: say so and stop.

## What to check

1. **The issue:** every acceptance criterion is met, and nothing out of scope was added.
2. **The oracle:** the tests named in the issue exist and actually test the behaviour; no test, invariant or spec was weakened.
3. **Determinism:** no wall-clock time, OS randomness, threads or direct I/O outside the replaceable interfaces; no behaviour that depends on `HashMap` order.
4. **Correctness:** edge cases, error handling, panics on bad input, off-by-one errors.
5. **Standards:** conventional structure and naming, no unnecessary dependencies or files.
6. **The summary:** the pull request description explains the change in plain language and matches what the code does.

## How to report

Post one comment on the pull request:

```markdown
## Review

### Findings
1. **[blocking]** `path/to/file.rs:42`: what is wrong and why.
2. **[minor]** `path/to/file.rs:10`: suggestion.

### Verdict
Changes requested | Approved
```

- **Blocking** findings must be fixed before approval. **Minor** ones may be left for later, with an issue.
- Report only real problems; do not invent findings to look thorough.
- Approve only when there are no blocking findings.

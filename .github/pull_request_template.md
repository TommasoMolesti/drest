## Summary

<!-- In plain language: what changes and why. The maintainer reads this, not the code. -->

Closes #

## How it was tested

<!-- Tests added or changed; which oracle proves it is correct. -->

## Risks

<!-- What could break; anything the reviewer should look at closely. -->

## Checklist

- [ ] `cargo fmt --all` and `cargo clippy --all-targets -- -D warnings` pass
- [ ] `cargo test --all` passes
- [ ] No spec, ADR, invariant or test was weakened
- [ ] Mistakes caught during this work are recorded in `docs/agent-log.md`

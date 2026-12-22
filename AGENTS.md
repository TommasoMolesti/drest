# Agent guidelines

Drest is written by LLM agents. These rules apply to every agent that works on this repository. Read them before every task, together with [`docs/architecture.md`](docs/architecture.md), the issue you are working on and the [architecture decision records](docs/adr/).

## Ownership

- The human maintainer owns `docs/` (roadmap, milestones, ADRs, specs, invariants) and the oracles: the tests and simulator checks that define what "correct" means ([ADR 2](docs/adr/0002-humans-own-specs-agents-own-code.md)).
- Agents own the implementation. To change a spec, an ADR or an oracle, open a **separate** pull request that explains why; never weaken a test to make code pass.
- Agents never merge pull requests ([ADR 8](docs/adr/0008-agents-review-before-the-human-merges.md)).

## Workflow

Follow [`docs/workflow.md`](docs/workflow.md). Small documentation and housekeeping changes go directly to `main` when the maintainer asks; code goes through one branch and one pull request per issue, grouping several commits on the same topic. When asked to review, follow [`docs/review.md`](docs/review.md).

## Standards

Always use the most common convention of the ecosystem unless an ADR says otherwise: standard Cargo workspace layout, `rustfmt` and `clippy` defaults, Conventional Commits, Nygard ADRs, GitHub issue and pull request templates. Do not add tools, files or dependencies a modern open source project would not normally have.

## Determinism

Drest will run inside a deterministic simulator ([ADR 4](docs/adr/0004-build-the-simulator-before-raft.md)). These rules apply from the first line of code, even before the simulator exists:

- No wall-clock time (`std::time::SystemTime`, `std::time::Instant`) outside a `Clock` interface.
- No randomness from the operating system; all randomness comes from a seeded generator passed in explicitly.
- No threads, async runtimes or timers outside interfaces the simulator can replace.
- All I/O (network, disk) goes through traits.
- Never let the iteration order of `HashMap` or `HashSet` affect behaviour or output; use `BTreeMap`/`BTreeSet` or sort explicitly.

## Code

- `cargo fmt --all` and `cargo clippy --all-targets -- -D warnings` must pass.
- `unsafe` code requires an ADR.
- A change that makes [`docs/architecture.md`](docs/architecture.md) wrong updates it in the same pull request.
- Every change ships with tests. A bug fix ships with a test that fails without the fix.
- New dependencies must be widely used and maintained; say why in the pull request.

## Commits and pull requests

- Commit messages follow [Conventional Commits](https://www.conventionalcommits.org/) in English: `feat:`, `fix:`, `docs:`, `test:`, `refactor:`, `ci:`, `chore:`, with an optional scope such as `feat(storage):`.
- Every commit is signed off and cryptographically signed: `git commit -s -S`. The sign-off (`Signed-off-by:`) certifies the [Developer Certificate of Origin](https://developercertificate.org/); the signature makes the commit show as verified on GitHub.
- Pull requests use the template and start with a plain-language summary: the maintainer does not read code, so the summary is what gets reviewed.

## Agent log

When a mistake made by an agent is caught by CI, a review or the simulator, add an entry to [`docs/agent-log.md`](docs/agent-log.md) in the same pull request as the fix.

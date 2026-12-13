# 7. License under MIT or Apache-2.0

Date: 2026-12-13

## Status

Accepted

## Context

An open source project needs a license; without one, nobody may legally use the code.

Options considered:

- **MIT only:** short and universally understood, but no patent grant;
- **Apache-2.0 only:** includes a patent grant, but is incompatible with GPLv2 projects;
- **copyleft (GPL, AGPL):** would discourage reuse, while the goal is a showcase and a learning project, not protecting a product;
- **MIT or Apache-2.0:** the convention of the Rust ecosystem, used by the language itself and most major crates.

## Decision

Drest is dual licensed under MIT or Apache-2.0, at the user's option. Contributions are accepted under the same terms.

## Consequences

- The repository contains `LICENSE-MIT` and `LICENSE-APACHE`.
- Every `Cargo.toml` declares `license = "MIT OR Apache-2.0"`.

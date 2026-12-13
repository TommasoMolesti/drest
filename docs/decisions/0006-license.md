# 0006: License: MIT or Apache-2.0

- **Date:** 2026-12-13
- **Status:** Accepted

## Decision

Drest is dual licensed under MIT or Apache-2.0, at the user's option. Contributions are accepted under the same terms. The crates declare `license = "MIT OR Apache-2.0"` in `Cargo.toml`.

## Why

- It is the convention of the Rust ecosystem, used by the language itself and most major crates.
- MIT is short and universally understood; Apache-2.0 adds an explicit patent grant that companies value. Offering both costs nothing.

## Rejected

- **MIT only:** fine, but less common for Rust projects and without the patent grant.
- **Apache-2.0 only:** fine, but incompatible with GPLv2 projects that might want to reuse code.
- **Copyleft (GPL, AGPL):** would discourage reuse; the goal is a showcase and a learning project, not protecting a product.

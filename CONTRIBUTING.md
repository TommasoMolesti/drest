# Contributing

Thanks for your interest in Drest.

Drest is an experiment in agent-driven engineering: the implementation is written by LLM agents, while the maintainer owns the specifications, the architecture decisions and the tests that decide what is correct. Read the [README](README.md) and the [architecture decision records](docs/adr/) to understand why.

## Reporting a bug or proposing a change

Open an issue using one of the templates. For a bug, include the seed and the command that reproduce it whenever possible.

## Pull requests

1. Open or pick an issue first, so the change is agreed before it is written.
2. Follow the rules in [`AGENTS.md`](AGENTS.md); they apply to humans too.
3. Keep the pull request small and fill in the template.
4. Sign off and sign every commit with `git commit -s -S`. By signing off you certify the [Developer Certificate of Origin](https://developercertificate.org/).
5. Make sure `cargo fmt --all`, `cargo clippy --all-targets -- -D warnings` and `cargo test --all` pass.

The full flow, including review, is described in [`docs/workflow.md`](docs/workflow.md).

## License

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in Drest by you, as defined in the Apache-2.0 license, shall be dual licensed under MIT or Apache-2.0, without any additional terms or conditions.

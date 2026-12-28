# Contributing to Dryrun

Thank you for your interest in contributing to Dryrun!

## Prerequisites

- **Rust 1.92+** (see `rust-toolchain.toml` and `Cargo.toml`)
- Git

## Development setup

Clone the repository and run the workspace test suite:

```sh
git clone https://github.com/saswatdutta1310/Dryrun.git
cd Dryrun
cargo test --workspace
```

## Required checks

Every change must pass the same checks enforced in CI (`.github/workflows/ci.yml`):

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo test -p dryrun-core --features failpoints
```

## Code standards

- **No `unsafe`, `unwrap`, or `expect` in production code:** `Cargo.toml` enforces `unsafe_code = "forbid"`, `clippy::unwrap_used = "deny"`, and `clippy::expect_used = "deny"`. Handle errors explicitly; `unwrap` and `expect` are only acceptable in tests.
- **Tests ship with the change:** Add or update unit/integration tests in the same commit as the behavior you add or fix.
- **Small, focused commits:** Use [Conventional Commits](https://www.conventionalcommits.org/) in the imperative mood with a subject under 72 characters (for example, `feat(cli): ...`, `fix(core): ...`, `docs: ...`).

## Pull requests

1. Keep each pull request focused on one logical change.
2. Run all four checks above before opening or updating your PR.
3. Describe what changed, why, and how you verified it.

## License

By contributing, you agree that your contributions will be dual-licensed under the [MIT](LICENSE-MIT) and [Apache-2.0](LICENSE-APACHE) licenses.

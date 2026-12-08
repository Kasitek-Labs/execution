# Contributing to KasiTek Labs Execution Engine

Thanks for your interest in contributing to **KasiTek Labs Execution Engine**.

This project follows the [KasiTek Labs Code of Conduct](https://github.com/Kasitek-Labs/.github/blob/main/CODE_OF_CONDUCT.md).

## Finding something to work on

- Browse open issues on the [contribute page](https://github.com/Kasitek-Labs/execution-engine/contribute) (`good first issue` and `help wanted`).
- For questions, architecture ideas, or protocol changes, start a thread in [KasiTek Labs Discussions](https://github.com/orgs/Kasitek-Labs/discussions) before opening a large PR.
- Comment on an issue before starting work so efforts aren't duplicated.

## Local setup

Requires a current stable **Rust** toolchain (`cargo`, `rustfmt`, `clippy`). For TypeScript SDK work, also install **Node.js 24+** and **pnpm 10+**.

```bash
git clone https://github.com/Kasitek-Labs/execution-engine.git
cd execution-engine
cargo build --workspace
```

## Verification

Run formatting, lints, and workspace tests before opening a pull request:

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

If you changed the TypeScript SDK:

```bash
cd sdk/typescript
pnpm install
pnpm build
pnpm test
```

For PostgreSQL integration tests, point `TEST_DATABASE_URL` at a dedicated test database:

```bash
TEST_DATABASE_URL=postgres://postgres:postgres@localhost:5432/engine_test \
cargo test -p engine-store-postgres --test postgres -- --ignored
```

## Architecture & guidelines

- Read the [documentation index](docs/README.md) and [architecture decisions](docs/decisions/README.md) before modifying lease, fencing, or journal semantics.
- Keep pull requests focused on one logical change, include tests for behaviour changes, and update docs when contracts change.

## Pull requests

1. Fork the repository and create a branch from `main`.
2. Make your changes and run the verification commands above.
3. Open a pull request against `main` describing what changed, why, and how you verified it.

## Security

Do not open public issues for security vulnerabilities. See [SECURITY.md](SECURITY.md).

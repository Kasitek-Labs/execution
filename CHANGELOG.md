# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.1.0] - 2026-12-09

### Added
- First public open-source release of **KasiTek Execution** (`Kasitek-Labs/execution`) under Apache-2.0.
- Durable execution engine (`kasitek-execution-server`, `kasitek-execution` CLI) with SQLite and PostgreSQL backends, leased workers, fenced step commits, crash replay, durable timers/signals/approvals, child execution trees, and budget accounting.
- Public Rust crates (`kasitek-execution-contracts`, `kasitek-execution-client`) and TypeScript SDK (`@kasitek/execution-client`).
- Standalone `Dockerfile` and tag-triggered release workflow publishing Linux release binaries, SHA-256 checksums, and attested `ghcr.io/kasitek-labs/execution` container images.

[Unreleased]: https://github.com/Kasitek-Labs/execution/compare/v0.1.0...HEAD
[0.1.0]: https://github.com/Kasitek-Labs/execution/releases/tag/v0.1.0

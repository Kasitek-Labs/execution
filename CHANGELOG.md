# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.1.0] - 2026-12-08

### Added
- First public open-source release under Apache-2.0 (`Kasitek-Labs/execution-engine`).
- Durable execution engine (`engine-server`, `execution-engine` CLI) with SQLite and PostgreSQL backends, leased workers, fenced step commits, crash replay, durable timers/signals/approvals, child execution trees, and budget accounting.
- Public Rust crates (`engine-contracts`, `engine-client`) and TypeScript SDK (`@kasitek/execution-engine-client`).
- Standalone `Dockerfile` and tag-triggered release workflow publishing Linux release binaries, SHA-256 checksums, and attested `ghcr.io/kasitek-labs/execution-engine` container images.

[Unreleased]: https://github.com/Kasitek-Labs/execution-engine/compare/v0.1.0...HEAD
[0.1.0]: https://github.com/Kasitek-Labs/execution-engine/releases/tag/v0.1.0

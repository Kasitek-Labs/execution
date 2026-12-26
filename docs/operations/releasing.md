# Releasing KasiTek Execution

This page covers release preparation, validation, dry runs, publication, and retries. Release versions are selected in the release change; this process does not prescribe a version bump. See [Versioning policy](../versioning.md) for version relationships and pre-1.0 rules.

## Workflow jobs and triggers

| Workflow / job | Runs on | Purpose |
| --- | --- | --- |
| `ci.yml` / `release-metadata` | Pull requests, pushes to `main`, manual CI | Runs release-validation script tests and checks current workspace/crate/SDK/changelog metadata. No release installation smoke tests. |
| `ci.yml` / `test` | Pull requests, pushes to `main`, manual CI | Rust formatting, clippy, workspace tests, and the SQLite restore drill. |
| `ci.yml` / `postgres` | Pull requests, pushes to `main`, manual CI | PostgreSQL store and multi-replica integration tests against a disposable service database. |
| `ci.yml` / `typescript` | Pull requests, pushes to `main`, manual CI | Builds the server binary and builds/tests the TypeScript SDK. |
| `ci.yml` / `deny` | Pull requests, pushes to `main`, manual CI | Existing cargo-deny policy check. |
| `release.yml` / `preflight` | Tag push `v*` or manual dispatch | Validates tag, workspace and crate versions, internal publishable dependency requirements, SDK version relationship, dated changelog, upgrade notes for storage/contracts/chart changes, and that the tag points at HEAD. Reports validated source identity. |
| `release.yml` / `verify-*` | Release only, conditionally | Reuses successful existing CI jobs for the exact release commit. Runs only a missing required job once. A failed or pending exact-commit CI result blocks publication instead of rerunning or reusing another commit. |
| `release.yml` / `package-binaries` | Release only (including dry runs) | Builds Linux x86-64 `kasitek-execution-server` and `kasitek-execution` once, creates the versioned archive plus `SHA256SUMS.txt`, verifies unpacked CLI `--help` and server `/health`, and uploads `execution-release-binaries` (retention 14 days). |
| `release.yml` / `package-sdk` | Release only (including dry runs) | Builds and packs the SDK once, verifies archive contents and an external install/import outside the checkout, writes `SDK_SHA256SUMS.txt`, and uploads `execution-sdk-tarball` (retention 14 days). |
| `release.yml` / `docker` | Release only when publishing | Retains the existing container build, push, tags, exact source/version labels, and build-provenance attestation. Exposes the image digest to release notes. |
| `release.yml` / `publish-npm` | Release only when publishing | Downloads the verified SDK tarball and publishes it with provenance; fails clearly if `NPM_TOKEN` (`NODE_AUTH_TOKEN`) is missing or registry state cannot be confirmed. |
| `release.yml` / `publish-crates` | Release only when publishing | Requires `CARGO_REGISTRY_TOKEN`, distinguishes confirmed published/missing crates.io versions from registry errors, runs `cargo publish --dry-run --locked` before publishing each missing publishable crate, and skips confirmed already-published versions. |
| `release.yml` / `github-release` | Release only when publishing | Downloads verified binary and SDK artifacts and creates the GitHub Release with changelog, source commit, published versions, binary checksums, container digest, and stored protocol/schema versions after crate, SDK, and container publication. |

All release jobs have finite timeouts. Normal PR checks stay lightweight; release builds, binary startup checks, and packed SDK install checks run only in the release workflow.

## Prepare a release

1. Update `[workspace.package].version` in `Cargo.toml` and the TypeScript SDK version in `sdk/typescript/package.json` according to [Versioning policy](../versioning.md). Crate `version.workspace = true` entries follow the workspace version.
2. Update explicit internal dependency requirements for publishable crates (`kasitek-execution-client` requiring `kasitek-execution-contracts`) to the release version.
3. Add `## [X.Y.Z] - YYYY-MM-DD` to `CHANGELOG.md`. Add `### Upgrade notes` whenever schema/contracts, SQLite/PostgreSQL storage code, or the Helm chart changes, including storage compatibility, backup, and rollout guidance.
4. Merge the release change to `main` and wait for CI on that exact commit to pass.
5. Create and push the tag `vX.Y.Z` pointing at that commit. Do not move or reuse release tags.

## Validate and rehearse without publishing

Local metadata validation (source-tag check is skipped only for this local pre-publication rehearsal):

```bash
node scripts/release/validate-release.mjs --tag vX.Y.Z --skip-source-check
node --test scripts/release/release-scripts.test.mjs
```

Binary packaging rehearsal using an existing binary directory (for example `target/release` after `cargo build --release -p kasitek-execution-server -p kasitek-execution-cli`):

```bash
cargo build --release -p kasitek-execution-server -p kasitek-execution-cli
bash scripts/release/package-binaries.sh vX.Y.Z
bash scripts/release/verify-binaries.sh "release-artifacts/kasitek-execution-vX.Y.Z-x86_64-unknown-linux-gnu.tar.gz"
```

SDK packaging rehearsal without registry writes:

```bash
cd sdk/typescript && pnpm install --frozen-lockfile && pnpm build && cd ../..
node scripts/release/pack-sdk.mjs --root . --out-dir release-artifacts
```

The SDK pack script writes the tarball and `SDK_SHA256SUMS.txt`, verifies required archive files, and installs/imports the tarball in a temporary directory outside the checkout.

Manual GitHub Actions rehearsal identifies the tagged source, validates metadata, reuses exact-commit CI or runs missing checks once, and uploads the verified binary and SDK artifacts without publishing:

```bash
gh workflow run release.yml -f tag=vX.Y.Z -f publish=false
```

`publish=false` is the default for manual dispatch. No crates.io, npm, GitHub Release, or container publication jobs run. Tag pushes always publish.

## Publication and retries

- **Tag push** (`v*`) publishes after preflight and verification. **Manual dispatch** only publishes when `publish=true`; `preflight` checks out the supplied tag and verifies it points at HEAD.
- Missing/failed required CI for the exact release commit blocks publication. A missing result may be run once by the release workflow; a failed or still-running result must be handled in CI by rerunning that workflow on the same commit (or releasing a new commit/version).
- Retry an ordinary failed job with **Re-run failed jobs** in the same workflow run (`gh run rerun <run-id> --failed`). Successful preflight and verified package jobs are reused.
- `publish-npm` verifies the packed SDK tarball's package name/version, computes its SHA512 integrity, and queries npm metadata (`name`, `version`, `dist.integrity`) first. A confirmed existing version is skipped only when package metadata and `dist.integrity` exactly match the verified tarball; a confirmed missing version (`E404`) publishes that exact tarball; mismatch, missing integrity, malformed metadata, and registry/auth/network errors fail instead of skipping. After an `EPUBLISHCONFLICT`, the post-conflict lookup must also confirm matching metadata and tarball integrity before treating the retry as a skip. The same verified tarball is reused by the GitHub Release job; released versions and tags are never overwritten or moved.
- `publish-crates` requires `CARGO_REGISTRY_TOKEN`; a missing secret fails with an actionable message instead of a successful skip. It queries each crate version, skips only confirmed already-published versions, fails on registry lookup errors, and runs `cargo publish --dry-run --locked` before publishing a missing crate. Ordinary failed jobs can be retried; released crate versions and tags are never overwritten or moved.
- Container publication uses the verified source commit and version. Its digest is recorded in the GitHub Release notes with build provenance.
- Any intentionally disabled publication (for example an unset credential) fails the corresponding release job; there is no silent-skip path in the release workflow.

# Versioning policy

- Releases use Git tags in the form `vMAJOR.MINOR.PATCH` with no prerelease suffix. The tag version must equal `[workspace.package].version` in `Cargo.toml` and every workspace package version.
- The workspace uses one shared version. All crates, the server binary, and the CLI are released together from that version.
- Publishable Rust crates are `kasitek-execution-contracts` and `kasitek-execution-client`. Other workspace crates set `publish = false` and are not published. A publishable crate must not depend on a non-publishable workspace crate, and every internal dependency between publishable crates must declare an explicit version requirement equal to the release version (for example `kasitek-execution-contracts = { version = "0.1.0", path = "..." }`).
- Pre-1.0 rules:
  - Before `1.0.0`, minor releases may contain breaking changes and patch releases are intended to be compatible fixes. APIs and storage formats may still change, so review the changelog upgrade notes before upgrading.
  - From `1.0.0`, normal Semantic Versioning applies to public crates, HTTP API, and CLI contracts.
- The TypeScript SDK (`@kasitek/execution-client`) is versioned separately from the Rust workspace and may use a different patch version when compatible:
  - Before `1.0.0`, the SDK `major.minor` must match the workspace `major.minor`; the SDK patch may be older than the workspace patch but never newer.
  - From `1.0.0`, the SDK major must match the workspace major; the SDK may be older but never newer.
  - Wire compatibility is negotiated through `/v1/protocol` (`PROTOCOL_VERSION = 1`), and persisted records carry `EXECUTION_SCHEMA_VERSION = 1`.
- Every release adds a dated `CHANGELOG.md` entry (`## [X.Y.Z] - YYYY-MM-DD`). Add a concise `### Upgrade notes` section whenever execution schema/contracts, SQLite or PostgreSQL storage code, or the Helm chart changes, covering compatibility and backup/restore steps.
- Released crate versions, npm package versions, and tags are immutable. Never move a release tag or publish over an existing version.

See [Releasing](operations/releasing.md) for validation, dry-run, publication, and retry procedures.

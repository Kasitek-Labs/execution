import test from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { chmodSync, existsSync, mkdtempSync, mkdirSync, readFileSync, writeFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import {
  compareSemver,
  parseChangelogSection,
  parseSemver,
  validateCargoWorkspace,
  validateReleaseMetadata,
  validateSdkRelationship,
  validateTag,
} from "./validate-release.mjs";
import { evaluateCiResults } from "./check-ci.mjs";

const root = resolve(new URL("../..", import.meta.url).pathname);
const script = (name) => join(root, "scripts/release", name);

const fakeNpmScript = `#!${process.execPath}
import { appendFileSync, existsSync, readFileSync, writeFileSync } from "node:fs";
const config = JSON.parse(readFileSync(process.env.FAKE_NPM_CONFIG, "utf8"));
const statePath = process.env.FAKE_NPM_STATE;
const state = existsSync(statePath) ? JSON.parse(readFileSync(statePath, "utf8")) : { view: 0, publish: 0 };
const args = process.argv.slice(2);
if (process.env.FAKE_NPM_LOG) appendFileSync(process.env.FAKE_NPM_LOG, JSON.stringify(args) + "\\n");
const pick = (name, index) => {
  const list = name === "view" ? config.views : config.publishes;
  if (Array.isArray(list)) return list[Math.min(index, list.length - 1)] ?? { status: 0 };
  return (name === "view" ? config.view : config.publish) ?? { status: 0 };
};
let response;
if (args[0] === "view") {
  response = pick("view", state.view);
  state.view += 1;
} else if (args[0] === "publish") {
  response = pick("publish", state.publish);
  state.publish += 1;
} else {
  response = { status: 1, stderr: "unexpected npm args: " + args.join(" ") };
}
writeFileSync(statePath, JSON.stringify(state));
process.stdout.write(response.stdout ?? "");
process.stderr.write(response.stderr ?? "");
process.exit(response.status ?? 0);
`;

function createSdkPublishFixture({
  name = "@kasitek/execution-client",
  version = "0.2.0",
  packed = {},
  packedManifest,
  npmConfig = () => ({ views: [] }),
} = {}) {
  const dir = mkdtempSync(join(tmpdir(), "execution-publish-npm-"));
  const rootDir = join(dir, "root");
  const artifactDir = join(rootDir, "release-artifacts");
  mkdirSync(join(rootDir, "sdk", "typescript"), { recursive: true });
  mkdirSync(artifactDir, { recursive: true });
  writeFileSync(join(rootDir, "sdk", "typescript", "package.json"), JSON.stringify({ name, version }));
  const staging = join(dir, "staging");
  mkdirSync(join(staging, "package"), { recursive: true });
  const packedPackage = { name: packed.name ?? name, version: packed.version ?? version, dependencies: {} };
  writeFileSync(
    join(staging, "package", "package.json"),
    packedManifest ?? JSON.stringify(packedPackage),
  );
  const tarballName = `${name.replace(/^@/, "").replace("/", "-")}-${version}.tgz`;
  const tarballPath = join(artifactDir, tarballName);
  const tar = spawnSync("tar", ["-czf", tarballPath, "-C", staging, "package/package.json"], { encoding: "utf8" });
  assert.equal(tar.status, 0, tar.stderr);
  const integrity = `sha512-${createHash("sha512").update(readFileSync(tarballPath)).digest("base64")}`;
  const configPath = join(dir, "npm-config.json");
  const statePath = join(dir, "npm-state.json");
  const npmPath = join(dir, "fake-npm.mjs");
  writeFileSync(npmPath, fakeNpmScript, { mode: 0o755 });
  chmodSync(npmPath, 0o755);
  const config = typeof npmConfig === "function"
    ? npmConfig({ integrity, tarballPath, tarballName, name, version })
    : npmConfig;
  writeFileSync(configPath, JSON.stringify(config));
  return { dir, rootDir, artifactDir, tarballPath, tarballName, integrity, npmPath, configPath, statePath, name, version };
}

function runPublishNpm(fixture) {
  const logPath = join(fixture.dir, "npm-log.jsonl");
  const result = spawnSync(
    process.execPath,
    [
      script("publish-npm.mjs"),
      "--root", fixture.rootDir,
      "--artifact-dir", fixture.artifactDir,
      "--npm", fixture.npmPath,
    ],
    {
      cwd: fixture.rootDir,
      encoding: "utf8",
      env: {
        ...process.env,
        NODE_AUTH_TOKEN: "test-token",
        FAKE_NPM_CONFIG: fixture.configPath,
        FAKE_NPM_STATE: fixture.statePath,
        FAKE_NPM_LOG: logPath,
      },
    },
  );
  const calls = existsSync(logPath)
    ? readFileSync(logPath, "utf8").trim().split("\n").filter(Boolean).map((line) => JSON.parse(line))
    : [];
  return { ...result, calls };
}

const packages = [
  { name: "kasitek-execution-contracts", version: "0.2.0", publish: null, dependencies: [] },
  {
    name: "kasitek-execution-client",
    version: "0.2.0",
    publish: null,
    dependencies: [{ name: "kasitek-execution-contracts", req: "^0.2.0", kind: null, path: "crates/kasitek-execution-contracts" }],
  },
  {
    name: "kasitek-execution-core",
    version: "0.2.0",
    publish: [],
    dependencies: [{ name: "kasitek-execution-contracts", req: "*", kind: null, path: "crates/kasitek-execution-contracts" }],
  },
];

function validInput(overrides = {}) {
  return {
    tag: "v0.2.0",
    workspaceVersion: "0.2.0",
    packages,
    sdkVersion: "0.2.0",
    changelog: [
      "# Changelog",
      "",
      "## [Unreleased]",
      "",
      "## [0.2.0] - 2026-12-20",
      "",
      "### Added",
      "- Release validation.",
      "",
      "[Unreleased]: https://example.test/compare/v0.1.0...HEAD",
    ].join("\n"),
    ...overrides,
  };
}

test("accepts matching workspace/tag/crates/SDK/changelog metadata", () => {
  const result = validateReleaseMetadata(validInput());
  assert.equal(result.version, "0.2.0");
  assert.equal(result.major_minor, "0.2");
  assert.deepEqual(result.rust_publishable_crates, ["kasitek-execution-client", "kasitek-execution-contracts"]);
  assert.equal(result.changelog_date, "2026-12-20");
});

test("rejects tag mismatches, crate version drift, and malformed tags", () => {
  assert.match(validateTag("v0.2.1", "0.2.0").join("\n"), /does not match Cargo\.toml/);
  assert.match(validateTag("v0.2.0-rc.1", "0.2.0").join("\n"), /plain semver/);
  assert.match(validateTag("0.2.0", "0.2.0").join("\n"), /must start with "v"/);
  const errors = [];
  validateCargoWorkspace({
    workspaceVersion: "0.2.0",
    tagVersion: "0.2.0",
    packages: [{ ...packages[0], version: "0.1.0" }, packages[1], packages[2]],
    errors,
  });
  assert.match(errors.join("\n"), /kasitek-execution-contracts version 0\.1\.0 does not match release version 0\.2\.0/);
  assert.throws(
    () => validateReleaseMetadata(validInput({ workspaceVersion: "0.2.1", tag: "v0.2.0" })),
    /does not match/,
  );
});

test("rejects stale, missing, or non-publishable internal dependency requirements", () => {
  const staleErrors = [];
  validateCargoWorkspace({
    workspaceVersion: "0.2.0",
    tagVersion: "0.2.0",
    packages: [
      packages[0],
      {
        ...packages[1],
        dependencies: [{ name: "kasitek-execution-contracts", req: "^0.1.0", kind: null, path: "crates/kasitek-execution-contracts" }],
      },
      packages[2],
    ],
    errors: staleErrors,
  });
  assert.match(staleErrors.join("\n"), /stale internal dependency version.*\^0\.1\.0/);

  const missingReqErrors = [];
  validateCargoWorkspace({
    workspaceVersion: "0.2.0",
    tagVersion: "0.2.0",
    packages: [
      packages[0],
      {
        ...packages[1],
        dependencies: [{ name: "kasitek-execution-contracts", req: "*", kind: null, path: "crates/kasitek-execution-contracts" }],
      },
      packages[2],
    ],
    errors: missingReqErrors,
  });
  assert.match(missingReqErrors.join("\n"), /explicit version requirement/);

  const unpublishedErrors = [];
  validateCargoWorkspace({
    workspaceVersion: "0.2.0",
    tagVersion: "0.2.0",
    packages: [
      packages[0],
      {
        ...packages[1],
        dependencies: [{ name: "kasitek-execution-core", req: "^0.2.0", kind: null, path: "crates/kasitek-execution-core" }],
      },
      packages[2],
    ],
    errors: unpublishedErrors,
  });
  assert.match(unpublishedErrors.join("\n"), /non-publishable workspace crate kasitek-execution-core/);
});

test("allows documented SDK/workspace differences and rejects incompatible or future SDK", () => {
  assert.deepEqual(validateSdkRelationship("0.2.1", "0.2.0"), []);
  assert.deepEqual(validateSdkRelationship("1.3.2", "1.0.0"), []);
  assert.match(validateSdkRelationship("0.2.1", "0.3.0").join("\n"), /major\.minor must match/);
  assert.match(validateSdkRelationship("0.2.1", "0.2.2").join("\n"), /cannot be newer/);
  assert.match(validateSdkRelationship("1.2.0", "2.0.0").join("\n"), /SDK major must match/);
  assert.ok(compareSemver(parseSemver("0.2.1", "a"), parseSemver("0.2.0", "b")) > 0);
});

test("rejects missing, undated, invalid, duplicate, or empty changelog entries", () => {
  assert.throws(
    () => validateReleaseMetadata(validInput({ changelog: "## [0.1.0] - 2026-12-09\n\n- Old\n" })),
    /missing a dated entry/,
  );
  assert.throws(
    () => validateReleaseMetadata(validInput({ changelog: "## [0.2.0]\n\n- Undated\n" })),
    /must include a date|missing a dated entry/,
  );
  assert.throws(
    () => validateReleaseMetadata(validInput({ changelog: "## [0.2.0] - 2026-02-31\n\n- Bad\n" })),
    /invalid calendar date/,
  );
  assert.throws(
    () => validateReleaseMetadata(validInput({ changelog: "## [0.2.0] - 2026-12-20\n\nNo bullet\n" })),
    /at least one bullet/,
  );
  assert.throws(
    () =>
      validateReleaseMetadata(
        validInput({ changelog: "## [0.2.0] - 2026-12-20\n\n- One\n\n## [0.2.0] - 2026-12-21\n\n- Two\n" }),
      ),
    /duplicate entries/,
  );
  assert.equal(parseChangelogSection("## [1.0.0] - 2027-01-02\n\n- One\n", "1.0.0").date, "2027-01-02");
});

test("requires upgrade notes when storage, schema/contracts, or chart compatibility changes", () => {
  const withoutNotes = validInput();
  assert.throws(
    () =>
      validateReleaseMetadata({
        ...withoutNotes,
        changedFiles: ["crates/kasitek-execution-store-postgres/src/lib.rs"],
      }),
    /### Upgrade notes/,
  );
  const withNotes = validInput({
    changelog: [
      "## [0.2.0] - 2026-12-20",
      "",
      "### Upgrade notes",
      "- Back up SQLite and PostgreSQL stores before upgrading.",
      "",
      "### Added",
      "- Release validation.",
    ].join("\n"),
  });
  assert.equal(
    validateReleaseMetadata({
      ...withNotes,
      changedFiles: ["crates/kasitek-execution-contracts/src/execution.rs"],
    }).version,
    "0.2.0",
  );
});

test("CLI validates tagged source and rejects a tag pointing at another commit", () => {
  const dir = mkdtempSync(join(tmpdir(), "execution-release-validate-"));
  try {
    mkdirSync(join(dir, "crates/demo/src"), { recursive: true });
    mkdirSync(join(dir, "sdk/typescript"), { recursive: true });
    writeFileSync(join(dir, "Cargo.toml"), [
      "[workspace]",
      'members = ["crates/demo"]',
      "",
      "[workspace.package]",
      'version = "0.2.0"',
      'edition = "2021"',
    ].join("\n"));
    writeFileSync(join(dir, "crates/demo/Cargo.toml"), [
      "[package]",
      'name = "demo"',
      "version.workspace = true",
      'edition.workspace = true',
    ].join("\n"));
    writeFileSync(join(dir, "crates/demo/src/lib.rs"), "pub fn demo() {}\n");
    writeFileSync(join(dir, "sdk/typescript/package.json"), JSON.stringify({ name: "@kasitek/demo-client", version: "0.2.0" }));
    writeFileSync(join(dir, "CHANGELOG.md"), "## [0.2.0] - 2026-12-20\n\n- One.\n");
    const git = (args) => spawnSync("git", ["-C", dir, ...args], {
      encoding: "utf8",
      env: { ...process.env, GIT_AUTHOR_NAME: "t", GIT_AUTHOR_EMAIL: "t@t", GIT_COMMITTER_NAME: "t", GIT_COMMITTER_EMAIL: "t@t" },
    });
    assert.equal(git(["init"]).status, 0);
    assert.equal(git(["add", "."]).status, 0);
    assert.equal(git(["commit", "-m", "one"]).status, 0);
    assert.equal(git(["tag", "v0.1.0"]).status, 0);
    writeFileSync(join(dir, "CHANGELOG.md"), "## [0.2.0] - 2026-12-20\n\n- Two.\n");
    assert.equal(git(["add", "."]).status, 0);
    assert.equal(git(["commit", "-m", "two"]).status, 0);
    const mismatch = spawnSync(process.execPath, [script("validate-release.mjs"), "--tag", "v0.1.0"], { cwd: dir, encoding: "utf8" });
    assert.equal(mismatch.status, 1);
    assert.match(mismatch.stderr, /points to|does not match/);
    const skipped = spawnSync(process.execPath, [script("validate-release.mjs"), "--tag", "v0.2.0", "--skip-source-check"], { cwd: dir, encoding: "utf8" });
    assert.equal(skipped.status, 0, skipped.stderr);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("CI evaluation reuses exact-commit success and blocks failed/other-commit-only results", () => {
  const required = ["test", "postgres", "typescript", "deny"];
  const successRun = (sha) => ({
    head_sha: sha,
    status: "completed",
    conclusion: "success",
    jobs: required.map((name) => ({ name, status: "completed", conclusion: "success" })),
  });
  assert.equal(evaluateCiResults({ runs: [successRun("abc")], sha: "abc", required }).status, "reused");
  assert.equal(evaluateCiResults({ runs: [successRun("other")], sha: "abc", required }).status, "missing");
  const failed = evaluateCiResults({
    runs: [
      successRun("other"),
      {
        head_sha: "abc",
        status: "completed",
        conclusion: "failure",
        jobs: [
          { name: "test", status: "completed", conclusion: "success" },
          { name: "postgres", status: "completed", conclusion: "failure" },
          { name: "typescript", status: "completed", conclusion: "success" },
          { name: "deny", status: "completed", conclusion: "success" },
        ],
      },
    ],
    sha: "abc",
    required,
  });
  assert.equal(failed.status, "failed");
  assert.deepEqual(failed.failed, ["postgres"]);
  const partial = evaluateCiResults({
    runs: [{ head_sha: "abc", status: "completed", conclusion: "success", jobs: [{ name: "test", status: "completed", conclusion: "success" }] }],
    sha: "abc",
    required,
  });
  assert.equal(partial.status, "missing");
  assert.deepEqual(partial.missing, ["postgres", "typescript", "deny"]);
  const pending = evaluateCiResults({
    runs: [{ head_sha: "abc", status: "in_progress", conclusion: null, jobs: [{ name: "test", status: "in_progress", conclusion: null }] }],
    sha: "abc",
    required,
  });
  assert.equal(pending.status, "pending");
});

test("publish-crates fails clearly when CARGO_REGISTRY_TOKEN is missing", () => {
  const result = spawnSync(script("publish-crates.sh"), [], {
    cwd: root,
    encoding: "utf8",
    env: { ...process.env, CARGO_REGISTRY_TOKEN: "" },
  });
  assert.equal(result.status, 1);
  assert.match(result.stderr, /CARGO_REGISTRY_TOKEN is required/);
});

test("publish-npm fails clearly when NODE_AUTH_TOKEN is missing", () => {
  const result = spawnSync(process.execPath, [script("publish-npm.mjs")], {
    cwd: root,
    encoding: "utf8",
    env: { ...process.env, NODE_AUTH_TOKEN: "" },
  });
  assert.equal(result.status, 1);
  assert.match(result.stderr, /NODE_AUTH_TOKEN is missing/);
});

test("publish-npm skips only when registry metadata and tarball SHA512 match", () => {
  const fixture = createSdkPublishFixture({
    npmConfig: ({ integrity, name, version }) => ({
      views: [{ status: 0, stdout: JSON.stringify({ name, version, "dist.integrity": integrity }) }],
    }),
  });
  try {
    const result = runPublishNpm(fixture);
    assert.equal(result.status, 0, result.stderr);
    assert.match(result.stdout, /matching metadata and dist\.integrity/);
    assert.equal(result.calls.filter((args) => args[0] === "publish").length, 0);
    assert.deepEqual(result.calls[0].slice(0, 3), ["view", `${fixture.name}@${fixture.version}`, "name"]);
    assert.ok(result.calls[0].includes("dist.integrity"));
  } finally {
    rmSync(fixture.dir, { recursive: true, force: true });
  }
});

test("publish-npm rejects mismatched, missing, malformed, or wrong-identity registry metadata", () => {
  const cases = [
    {
      label: /does not match packed tarball SHA512/,
      config: ({ name, version }) => ({
        views: [{ status: 0, stdout: JSON.stringify({ name, version, "dist.integrity": "sha512-different" }) }],
      }),
    },
    {
      label: /missing dist\.integrity/,
      config: ({ name, version }) => ({
        views: [{ status: 0, stdout: JSON.stringify({ name, version }) }],
      }),
    },
    {
      label: /malformed metadata/,
      config: () => ({ views: [{ status: 0, stdout: "not json" }] }),
    },
    {
      label: /package name .*expected/,
      config: ({ version, integrity }) => ({
        views: [{
          status: 0,
          stdout: JSON.stringify({ name: "@kasitek/other-client", version, "dist.integrity": integrity }),
        }],
      }),
    },
    {
      label: /version .*expected/,
      config: ({ name, integrity }) => ({
        views: [{
          status: 0,
          stdout: JSON.stringify({ name, version: "9.9.9", "dist.integrity": integrity }),
        }],
      }),
    },
  ];
  for (const { label, config } of cases) {
    const fixture = createSdkPublishFixture({ npmConfig: config });
    try {
      const result = runPublishNpm(fixture);
      assert.equal(result.status, 1);
      assert.match(result.stderr, label);
      assert.equal(result.calls.filter((args) => args[0] === "publish").length, 0);
    } finally {
      rmSync(fixture.dir, { recursive: true, force: true });
    }
  }
});

test("publish-npm fails on npm auth and network errors without publishing", () => {
  for (const stderr of [
    "npm error code E401\nnpm error 401 Unauthorized",
    "npm error code EAI_AGAIN\nnpm error network request failed",
  ]) {
    const fixture = createSdkPublishFixture({
      npmConfig: () => ({ views: [{ status: 1, stdout: "", stderr }] }),
    });
    try {
      const result = runPublishNpm(fixture);
      assert.equal(result.status, 1);
      assert.match(result.stderr, /registry query failed/);
      assert.match(result.stderr, /E401|EAI_AGAIN/);
      assert.equal(result.calls.filter((args) => args[0] === "publish").length, 0);
    } finally {
      rmSync(fixture.dir, { recursive: true, force: true });
    }
  }
});

test("publish-npm publishes the exact verified tarball after a confirmed E404", () => {
  const fixture = createSdkPublishFixture({
    npmConfig: () => ({
      views: [{ status: 1, stdout: "", stderr: "npm error code E404\nnpm error 404 Not Found" }],
      publish: { status: 0, stdout: "+ published\n", stderr: "" },
    }),
  });
  try {
    const result = runPublishNpm(fixture);
    assert.equal(result.status, 0, result.stderr);
    assert.match(result.stdout, /Published/);
    const publishes = result.calls.filter((args) => args[0] === "publish");
    assert.equal(publishes.length, 1);
    assert.deepEqual(publishes[0], ["publish", fixture.tarballPath, "--provenance", "--access", "public"]);
    assert.deepEqual(result.calls[0].slice(0, 3), ["view", `${fixture.name}@${fixture.version}`, "name"]);
  } finally {
    rmSync(fixture.dir, { recursive: true, force: true });
  }
});

test("publish-npm verifies metadata and integrity after an EPUBLISHCONFLICT", () => {
  const conflict = {
    status: 1,
    stderr: "npm error code EPUBLISHCONFLICT\nnpm error cannot publish over previously published versions",
  };
  const match = createSdkPublishFixture({
    npmConfig: ({ name, version, integrity }) => ({
      views: [
        { status: 1, stdout: "", stderr: "npm error code E404\nnpm error 404 Not Found" },
        { status: 0, stdout: JSON.stringify({ name, version, "dist.integrity": integrity }) },
      ],
      publish: conflict,
    }),
  });
  try {
    const result = runPublishNpm(match);
    assert.equal(result.status, 0, result.stderr);
    assert.match(result.stdout, /after a publish conflict/);
    assert.equal(result.calls.filter((args) => args[0] === "view").length, 2);
    assert.equal(result.calls.filter((args) => args[0] === "publish").length, 1);
  } finally {
    rmSync(match.dir, { recursive: true, force: true });
  }

  const mismatch = createSdkPublishFixture({
    npmConfig: ({ name, version }) => ({
      views: [
        { status: 1, stdout: "", stderr: "npm error code E404\nnpm error 404 Not Found" },
        { status: 0, stdout: JSON.stringify({ name, version, "dist.integrity": "sha512-different" }) },
      ],
      publish: conflict,
    }),
  });
  try {
    const result = runPublishNpm(mismatch);
    assert.equal(result.status, 1);
    assert.match(result.stderr, /could not be verified as the exact packed tarball/);
    assert.match(result.stderr, /does not match packed tarball SHA512/);
    assert.equal(result.calls.filter((args) => args[0] === "view").length, 2);
    assert.equal(result.calls.filter((args) => args[0] === "publish").length, 1);
  } finally {
    rmSync(mismatch.dir, { recursive: true, force: true });
  }
});

test("publish-npm rejects a tarball whose packed package identity differs from SDK metadata", () => {
  const fixture = createSdkPublishFixture({
    packed: { name: "@kasitek/execution-client", version: "9.9.9" },
  });
  try {
    const result = runPublishNpm(fixture);
    assert.equal(result.status, 1);
    assert.match(result.stderr, /Packed tarball .* contains .*9\.9\.9; expected .*0\.2\.0/);
    assert.equal(result.calls.length, 0);
  } finally {
    rmSync(fixture.dir, { recursive: true, force: true });
  }
});


test("latest CI run blocks historical success for the same commit", () => {
  const sha = "a".repeat(40);
  const oldRun = { id: 1, head_sha: sha, status: "completed", conclusion: "success", jobs: [{ name: "verify", status: "completed", conclusion: "success" }] };
  const failedRun = { id: 2, head_sha: sha, status: "completed", conclusion: "failure", jobs: [{ name: "verify", status: "completed", conclusion: "failure" }] };
  assert.equal(evaluateCiResults({ sha, required: ["verify"], runs: [oldRun, failedRun] }).status, "failed");
  const pendingRun = { ...failedRun, status: "in_progress", conclusion: null, jobs: [{ name: "verify", status: "in_progress", conclusion: null }] };
  assert.equal(evaluateCiResults({ sha, required: ["verify"], runs: [oldRun, pendingRun] }).status, "pending");
});

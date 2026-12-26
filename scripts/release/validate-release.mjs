#!/usr/bin/env node
import { execFileSync } from "node:child_process";
import { appendFileSync, readFileSync } from "node:fs";
import { join, resolve } from "node:path";

const SEMVER = /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$/;

export function parseSemver(value, label) {
  const match = typeof value === "string" ? SEMVER.exec(value) : null;
  if (!match) {
    throw new Error(`${label} must be plain semver X.Y.Z without prerelease/build metadata; found ${JSON.stringify(value)}`);
  }
  return { major: Number(match[1]), minor: Number(match[2]), patch: Number(match[3]) };
}

export function compareSemver(left, right) {
  for (const field of ["major", "minor", "patch"]) {
    if (left[field] !== right[field]) return left[field] - right[field];
  }
  return 0;
}

export function validateTag(tag, workspaceVersion) {
  const errors = [];
  if (typeof tag !== "string" || !tag.startsWith("v")) {
    errors.push(`release tag must start with "v" (got ${JSON.stringify(tag)})`);
    return errors;
  }
  let tagVersion;
  try {
    tagVersion = parseSemver(tag.slice(1), "release tag");
  } catch (error) {
    errors.push(error.message);
    return errors;
  }
  let workspace;
  try {
    workspace = parseSemver(workspaceVersion, "Cargo.toml workspace.package.version");
  } catch (error) {
    errors.push(error.message);
    return errors;
  }
  if (compareSemver(tagVersion, workspace) !== 0) {
    errors.push(`release tag ${tag} does not match Cargo.toml workspace.package.version ${workspaceVersion}`);
  }
  return errors;
}

export function validateSdkRelationship(workspaceVersion, sdkVersion) {
  const errors = [];
  let workspace;
  let sdk;
  try {
    workspace = parseSemver(workspaceVersion, "Cargo.toml workspace.package.version");
  } catch (error) {
    errors.push(error.message);
  }
  try {
    sdk = parseSemver(sdkVersion, "SDK package.json version");
  } catch (error) {
    errors.push(error.message);
  }
  if (!workspace || !sdk) return errors;

  if (workspace.major === 0) {
    if (sdk.major !== workspace.major || sdk.minor !== workspace.minor) {
      errors.push(
        `SDK version ${sdkVersion} is incompatible with workspace ${workspaceVersion}: before 1.0, SDK major.minor must match the workspace major.minor`,
      );
    }
  } else if (sdk.major !== workspace.major) {
    errors.push(
      `SDK version ${sdkVersion} is incompatible with workspace ${workspaceVersion}: SDK major must match the workspace major`,
    );
  }
  if (compareSemver(sdk, workspace) > 0) {
    errors.push(`SDK version ${sdkVersion} cannot be newer than workspace version ${workspaceVersion}`);
  }
  return errors;
}

export function parseChangelogSection(changelog, version) {
  const lines = changelog.split(/\r?\n/);
  const headings = [];
  const headingPattern = /^##\s+\[([^\]]+)\]\s*(?:-\s*(\d{4}-\d{2}-\d{2}))?\s*$/;
  for (let index = 0; index < lines.length; index += 1) {
    const match = headingPattern.exec(lines[index]);
    if (match) headings.push({ version: match[1], date: match[2], index });
  }
  const matches = headings.filter((heading) => heading.version === version);
  if (matches.length === 0) {
    const error = new Error(
      `CHANGELOG.md is missing a dated entry "## [${version}] - YYYY-MM-DD" for release version ${version}`,
    );
    error.code = "MISSING_CHANGELOG_ENTRY";
    throw error;
  }
  if (matches.length > 1) {
    const error = new Error(`CHANGELOG.md has duplicate entries for version ${version}`);
    error.code = "DUPLICATE_CHANGELOG_ENTRY";
    throw error;
  }
  const heading = matches[0];
  if (!heading.date) {
    const error = new Error(
      `CHANGELOG.md entry for ${version} must include a date in the form "## [${version}] - YYYY-MM-DD"`,
    );
    error.code = "UNDATED_CHANGELOG_ENTRY";
    throw error;
  }
  const parsedDate = new Date(`${heading.date}T00:00:00Z`);
  if (Number.isNaN(parsedDate.getTime()) || parsedDate.toISOString().slice(0, 10) !== heading.date) {
    const error = new Error(`CHANGELOG.md entry for ${version} has an invalid calendar date: ${heading.date}`);
    error.code = "INVALID_CHANGELOG_DATE";
    throw error;
  }
  const nextHeading = headings.find((candidate) => candidate.index > heading.index);
  let end = nextHeading ? nextHeading.index : lines.length;
  for (let index = heading.index + 1; index < end; index += 1) {
    if (/^\[[^\]]+\]:\s/.test(lines[index])) {
      end = index;
      break;
    }
  }
  const body = lines.slice(heading.index + 1, end).join("\n").trim();
  if (!/^-\s+\S/m.test(body)) {
    const error = new Error(`CHANGELOG.md entry for ${version} must contain at least one bullet under the dated heading`);
    error.code = "EMPTY_CHANGELOG_ENTRY";
    throw error;
  }
  return { version, date: heading.date, body };
}

function isPublishable(pkg) {
  return pkg.publish === null || pkg.publish === undefined || (Array.isArray(pkg.publish) && pkg.publish.length > 0);
}

function normalizeRequirement(req) {
  if (typeof req !== "string") return null;
  const trimmed = req.trim();
  if (!trimmed || trimmed === "*") return null;
  const match = /^(?:\^|=|~)?(\d+\.\d+\.\d+)$/.exec(trimmed);
  return match ? match[1] : null;
}

export function validateCargoWorkspace({ workspaceVersion, packages, tagVersion, errors }) {
  if (workspaceVersion !== tagVersion) {
    errors.push(`Cargo.toml workspace.package.version ${workspaceVersion} does not match release version ${tagVersion}`);
  }
  const byName = new Map(packages.map((pkg) => [pkg.name, pkg]));
  const publishable = new Set(packages.filter(isPublishable).map((pkg) => pkg.name));
  if (publishable.size === 0) errors.push("no publishable Rust crates were found in the workspace");
  for (const pkg of packages) {
    if (pkg.version !== tagVersion) {
      errors.push(`Rust package ${pkg.name} version ${pkg.version} does not match release version ${tagVersion}`);
    }
    if (!publishable.has(pkg.name)) continue;
    for (const dependency of pkg.dependencies ?? []) {
      if (!dependency.path) continue;
      const target = byName.get(dependency.name);
      if (!target) {
        errors.push(`publishable crate ${pkg.name} has a path dependency ${dependency.name} outside the workspace`);
        continue;
      }
      if (!publishable.has(target.name)) {
        errors.push(
          `publishable crate ${pkg.name} depends on non-publishable workspace crate ${target.name}; cargo publish would leave an unresolved dependency`,
        );
        continue;
      }
      const explicitVersion = normalizeRequirement(dependency.req);
      if (!explicitVersion) {
        errors.push(
          `publishable crate ${pkg.name} must declare an explicit version requirement for internal dependency ${target.name} equal to ${tagVersion} (found ${JSON.stringify(dependency.req)})`,
        );
      } else if (explicitVersion !== tagVersion) {
        errors.push(
          `stale internal dependency version in publishable crate ${pkg.name} -> ${target.name}: requirement ${dependency.req} does not match release version ${tagVersion}`,
        );
      }
    }
  }
}

export function validateReleaseMetadata({
  tag,
  workspaceVersion,
  packages,
  sdkVersion,
  changelog,
  changedFiles = [],
}) {
  const errors = [];
  errors.push(...validateTag(tag, workspaceVersion));
  errors.push(...validateSdkRelationship(workspaceVersion, sdkVersion));
  const tagVersion = typeof tag === "string" && tag.startsWith("v") ? tag.slice(1) : "";
  let tagVersionValid = false;
  try {
    parseSemver(tagVersion, "release tag");
    tagVersionValid = true;
  } catch (error) {
    errors.push(error.message);
  }
  if (tagVersionValid) {
    validateCargoWorkspace({ workspaceVersion, packages, tagVersion, errors });
  }

  let section = null;
  try {
    section = parseChangelogSection(changelog, tagVersion);
  } catch (error) {
    errors.push(error.message);
  }

  if (section) {
    const storageOrCompatibilityChanged = changedFiles.some((file) =>
      /^(?:crates\/kasitek-execution-contracts\/src\/execution\.rs|crates\/kasitek-execution-store-(?:sqlite|postgres)\/src\/lib\.rs|charts\/execution\/)/.test(file),
    );
    if (storageOrCompatibilityChanged && !/^###\s+Upgrade notes\s*$/m.test(section.body)) {
      errors.push(
        `CHANGELOG.md entry for ${tagVersion} must include "### Upgrade notes" because storage, schema/contracts, or Helm compatibility changed`,
      );
    }
    if (/^###\s+Upgrade notes\s*$/m.test(section.body) && !/^###\s+Upgrade notes\s*\n+(?:.+\n)*?-\s+\S/m.test(section.body)) {
      errors.push(`CHANGELOG.md "### Upgrade notes" for ${tagVersion} must include at least one bullet`);
    }
  }

  if (errors.length > 0) {
    const error = new Error(["Release validation failed:", ...errors.map((item) => `- ${item}`)].join("\n"));
    error.code = "RELEASE_VALIDATION_FAILED";
    throw error;
  }
  const parsed = parseSemver(tagVersion, "release tag");
  return {
    tag,
    version: tagVersion,
    major_minor: `${parsed.major}.${parsed.minor}`,
    sdk_version: sdkVersion,
    changelog_date: section.date,
    rust_publishable_crates: packages.filter(isPublishable).map((pkg) => pkg.name).sort(),
  };
}

function readWorkspaceVersion(root) {
  const cargo = readFileSync(join(root, "Cargo.toml"), "utf8");
  const section = /\[workspace\.package\]([\s\S]*?)(?:\n\[|$)/.exec(cargo);
  if (!section) throw new Error("Cargo.toml is missing [workspace.package]");
  const version = /^\s*version\s*=\s*"([^"]+)"/m.exec(section[1]);
  if (!version) throw new Error("Cargo.toml [workspace.package] is missing version");
  return version[1];
}

export function loadCargoPackages(root) {
  const output = execFileSync("cargo", ["metadata", "--no-deps", "--format-version", "1"], {
    cwd: root,
    encoding: "utf8",
    maxBuffer: 16 * 1024 * 1024,
  });
  const metadata = JSON.parse(output);
  return metadata.packages.map((pkg) => ({
    name: pkg.name,
    version: pkg.version,
    publish: pkg.publish,
    dependencies: (pkg.dependencies ?? []).map((dependency) => ({
      name: dependency.name,
      req: dependency.req,
      kind: dependency.kind,
      path: dependency.path ?? null,
    })),
  }));
}

export function readProjectMetadata(root) {
  const workspaceVersion = readWorkspaceVersion(root);
  const packages = loadCargoPackages(root);
  const sdkPackage = JSON.parse(readFileSync(join(root, "sdk/typescript/package.json"), "utf8"));
  const changelog = readFileSync(join(root, "CHANGELOG.md"), "utf8");
  return { workspaceVersion, packages, sdkVersion: sdkPackage.version, sdkName: sdkPackage.name, changelog };
}

function git(root, args) {
  return execFileSync("git", ["-C", root, ...args], { encoding: "utf8" }).trim();
}

export function validateSourceCommit(root, tag) {
  const head = git(root, ["rev-parse", "HEAD"]);
  let tagCommit;
  try {
    tagCommit = git(root, ["rev-parse", `${tag}^{commit}`]);
  } catch {
    throw new Error(`release tag ${tag} does not exist; check out and push the validated tag before running the release`);
  }
  if (tagCommit !== head) {
    throw new Error(
      `release tag ${tag} points to ${tagCommit}, but HEAD is ${head}; manual release execution must check out the validated tagged source`,
    );
  }
  let previousTag = null;
  try {
    previousTag = git(root, ["describe", "--tags", "--abbrev=0", `${tag}^{commit}^`]);
  } catch {
    previousTag = null;
  }
  let changedFiles = [];
  if (previousTag) {
    changedFiles = git(root, ["diff", "--name-only", `${previousTag}..${head}`])
      .split("\n")
      .map((line) => line.trim())
      .filter(Boolean);
  }
  return { head, tagCommit, previousTag, changedFiles };
}

function parseArgs(argv) {
  const args = { root: process.cwd(), tag: null, skipSourceCheck: false, output: null };
  for (let index = 0; index < argv.length; index += 1) {
    const token = argv[index];
    if (token === "--root") args.root = resolve(argv[++index]);
    else if (token === "--tag") args.tag = argv[++index];
    else if (token === "--skip-source-check") args.skipSourceCheck = true;
    else if (token === "--output") args.output = argv[++index];
    else if (token === "--help" || token === "-h") {
      console.log("Usage: node scripts/release/validate-release.mjs --tag vX.Y.Z [--root DIR] [--skip-source-check] [--output FILE]");
      process.exit(0);
    } else {
      throw new Error(`Unknown argument: ${token}`);
    }
  }
  if (!args.tag) throw new Error("--tag vX.Y.Z is required");
  return args;
}

function main() {
  const args = parseArgs(process.argv.slice(2));
  const root = args.root;
  const metadata = readProjectMetadata(root);
  let source = { head: "", changedFiles: [] };
  if (!args.skipSourceCheck) source = validateSourceCommit(root, args.tag);
  else {
    try {
      source.head = git(root, ["rev-parse", "HEAD"]);
    } catch {
      source.head = "unknown";
    }
  }
  const result = validateReleaseMetadata({
    tag: args.tag,
    workspaceVersion: metadata.workspaceVersion,
    packages: metadata.packages,
    sdkVersion: metadata.sdkVersion,
    changelog: metadata.changelog,
    changedFiles: source.changedFiles,
  });
  result.source_sha = source.head;
  if (args.output) {
    const lines = Object.entries({
      tag: result.tag,
      version: result.version,
      major_minor: result.major_minor,
      sdk_version: result.sdk_version,
      changelog_date: result.changelog_date,
      rust_publishable_crates: result.rust_publishable_crates.join(","),
      source_sha: source.head,
    }).map(([key, value]) => `${key}=${value}`);
    appendFileSync(args.output, `${lines.join("\n")}\n`);
  }
  console.log(
    `Release validated: ${result.tag} at ${source.head} (workspace ${result.version}, SDK ${result.sdk_version}, publishable crates ${result.rust_publishable_crates.join(", ")}, changelog ${result.changelog_date})`,
  );
}

if (process.argv[1] && resolve(process.argv[1]) === resolve(new URL(import.meta.url).pathname)) {
  try {
    main();
  } catch (error) {
    console.error(error.message);
    process.exit(1);
  }
}

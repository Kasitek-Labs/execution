#!/usr/bin/env node
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, readFileSync, readdirSync } from "node:fs";
import { join, resolve } from "node:path";

const E404_PATTERN = /\bE404\b|404 Not Found|is not in this registry|is not in the npm registry|No match found for version/i;

function parseArgs(argv) {
  const args = { root: process.cwd(), artifactDir: null, npm: "npm" };
  for (let index = 0; index < argv.length; index += 1) {
    const token = argv[index];
    if (token === "--root") args.root = resolve(argv[++index]);
    else if (token === "--artifact-dir") args.artifactDir = resolve(argv[++index]);
    else if (token === "--npm") args.npm = argv[++index];
    else if (token === "--help" || token === "-h") {
      console.log("Usage: node scripts/release/publish-npm.mjs [--root DIR] [--artifact-dir DIR]");
      process.exit(0);
    } else {
      throw new Error(`Unknown argument: ${token}`);
    }
  }
  if (!args.artifactDir) args.artifactDir = join(args.root, "release-artifacts");
  return args;
}

function runNpm(npm, args, options = {}) {
  return spawnSync(npm, args, { encoding: "utf8", ...options });
}

function verifyTarballIdentity(tarballPath, pkg) {
  const extracted = spawnSync("tar", ["-xOf", tarballPath, "package/package.json"], { encoding: "utf8" });
  if (extracted.error) {
    throw new Error(`Could not read package/package.json from ${tarballPath}: ${extracted.error.message}`);
  }
  if (extracted.status !== 0) {
    const detail = [extracted.stdout, extracted.stderr].filter(Boolean).join("\n").trim();
    throw new Error(`Could not read package/package.json from ${tarballPath}${detail ? `: ${detail}` : ""}`);
  }
  let packed;
  try {
    packed = JSON.parse(extracted.stdout);
  } catch (error) {
    throw new Error(`Packed package/package.json in ${tarballPath} is malformed JSON: ${error.message}`);
  }
  if (!packed || typeof packed !== "object" || Array.isArray(packed)) {
    throw new Error(`Packed package/package.json in ${tarballPath} is malformed`);
  }
  if (packed.name !== pkg.name || packed.version !== pkg.version) {
    throw new Error(
      `Packed tarball ${tarballPath} contains ${packed.name}@${packed.version}; expected ${pkg.name}@${pkg.version}`,
    );
  }
}

function tarballIntegrity(tarballPath) {
  const digest = createHash("sha512").update(readFileSync(tarballPath)).digest("base64");
  return `sha512-${digest}`;
}

function metadataIntegrity(metadata) {
  if (Object.prototype.hasOwnProperty.call(metadata, "dist.integrity")) {
    return { present: true, value: metadata["dist.integrity"] };
  }
  if (Object.prototype.hasOwnProperty.call(metadata, "dist")) {
    if (!metadata.dist || typeof metadata.dist !== "object" || Array.isArray(metadata.dist)) {
      return { malformed: true };
    }
    if (Object.prototype.hasOwnProperty.call(metadata.dist, "integrity")) {
      return { present: true, value: metadata.dist.integrity };
    }
  }
  return { present: false };
}

function registryVersionState(npm, packageName, version, expectedIntegrity) {
  const query = runNpm(npm, ["view", `${packageName}@${version}`, "name", "version", "dist.integrity", "--json"]);
  if (query.error) {
    return { state: "error", detail: `npm view failed to run: ${query.error.message}` };
  }
  if (query.status === 0) {
    const value = query.stdout.trim();
    if (!value) {
      return { state: "error", detail: `npm view returned malformed metadata for ${packageName}@${version}: empty response` };
    }
    let metadata;
    try {
      metadata = JSON.parse(value);
    } catch {
      return { state: "error", detail: `npm view returned malformed metadata for ${packageName}@${version}: invalid JSON` };
    }
    if (!metadata || typeof metadata !== "object" || Array.isArray(metadata)) {
      return { state: "error", detail: `npm view returned malformed metadata for ${packageName}@${version}` };
    }
    if (typeof metadata.name !== "string" || typeof metadata.version !== "string") {
      return { state: "error", detail: `npm view returned malformed metadata for ${packageName}@${version}: missing package name or version` };
    }
    if (metadata.name !== packageName) {
      return {
        state: "error",
        detail: `npm view returned package name ${JSON.stringify(metadata.name)} for ${packageName}@${version}; expected ${JSON.stringify(packageName)}`,
      };
    }
    if (metadata.version !== version) {
      return {
        state: "error",
        detail: `npm view returned version ${JSON.stringify(metadata.version)} for ${packageName}@${version}; expected ${JSON.stringify(version)}`,
      };
    }
    const integrity = metadataIntegrity(metadata);
    if (integrity.malformed) {
      return { state: "error", detail: `npm view returned malformed dist metadata for ${packageName}@${version}` };
    }
    if (!integrity.present || integrity.value === null || integrity.value === undefined || integrity.value === "") {
      return {
        state: "error",
        detail: `npm view metadata for ${packageName}@${version} is missing dist.integrity; refusing to treat the existing version as the verified tarball`,
      };
    }
    if (typeof integrity.value !== "string") {
      return {
        state: "error",
        detail: `npm view returned malformed dist.integrity for ${packageName}@${version}: ${JSON.stringify(integrity.value)}`,
      };
    }
    if (integrity.value !== expectedIntegrity) {
      return {
        state: "error",
        detail: `npm dist.integrity ${integrity.value} does not match packed tarball SHA512 ${expectedIntegrity} for ${packageName}@${version}; refusing to skip publication`,
      };
    }
    return { state: "published" };
  }
  const detail = [query.stdout, query.stderr].filter(Boolean).join("\n").trim();
  if (E404_PATTERN.test(detail)) {
    return { state: "missing" };
  }
  return { state: "error", detail: detail || `npm view exited with ${query.status}` };
}

function main() {
  const args = parseArgs(process.argv.slice(2));
  const sdkDir = join(args.root, "sdk/typescript");
  const pkg = JSON.parse(readFileSync(join(sdkDir, "package.json"), "utf8"));
  const token = process.env.NODE_AUTH_TOKEN?.trim();
  if (!token) {
    throw new Error(
      `NODE_AUTH_TOKEN is missing. Configure the NPM_TOKEN repository secret with publish access for ${pkg.name}; refusing to skip a required npm publication.`,
    );
  }
  const tarballs = existsSync(args.artifactDir)
    ? readdirSync(args.artifactDir).filter((name) => name.endsWith(".tgz"))
    : [];
  if (tarballs.length !== 1) {
    throw new Error(`expected exactly one SDK tarball in ${args.artifactDir}, found ${tarballs.length}`);
  }
  const tarball = join(args.artifactDir, tarballs[0]);
  verifyTarballIdentity(tarball, pkg);
  const expectedIntegrity = tarballIntegrity(tarball);
  const before = registryVersionState(args.npm, pkg.name, pkg.version, expectedIntegrity);
  if (before.state === "published") {
    console.log(
      `${pkg.name}@${pkg.version} is confirmed already published on npm with matching metadata and dist.integrity ${expectedIntegrity}; skipping publication.`,
    );
    return;
  }
  if (before.state === "error") {
    throw new Error(
      `Could not confirm whether ${pkg.name}@${pkg.version} matches the verified tarball; registry query failed: ${before.detail}. Refusing to publish blindly or skip.`,
    );
  }

  const publish = runNpm(
    args.npm,
    ["publish", tarball, "--provenance", "--access", "public"],
    { cwd: args.root, stdio: ["ignore", "pipe", "pipe"] },
  );
  if (publish.status === 0) {
    console.log(`Published ${pkg.name}@${pkg.version} from ${tarballs[0]}`);
    return;
  }
  const detail = [publish.stdout, publish.stderr, publish.error?.message].filter(Boolean).join("\n").trim();
  if (/previously published|cannot publish over|EPUBLISHCONFLICT|\bE409\b/i.test(detail)) {
    const after = registryVersionState(args.npm, pkg.name, pkg.version, expectedIntegrity);
    if (after.state === "published") {
      console.log(
        `${pkg.name}@${pkg.version} is confirmed already published on npm after a publish conflict with matching metadata and dist.integrity ${expectedIntegrity}; skipping retry.`,
      );
      return;
    }
    throw new Error(
      `npm publish conflicted for ${pkg.name}@${pkg.version}, but the existing registry package could not be verified as the exact packed tarball: ${after.state === "error" ? after.detail : "registry version is still missing"}.`,
    );
  }
  throw new Error(`npm publish failed for ${pkg.name}@${pkg.version}:\n${detail}`);
}

try {
  main();
} catch (error) {
  console.error(error.message);
  process.exit(1);
}

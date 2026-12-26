#!/usr/bin/env node
import { readFileSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import {
  parseChangelogSection,
  readProjectMetadata,
  validateReleaseMetadata,
} from "./validate-release.mjs";

function parseArgs(argv) {
  const args = {
    root: process.cwd(),
    tag: null,
    sha: null,
    dockerDigest: "",
    checksumsFile: null,
    output: null,
  };
  for (let index = 0; index < argv.length; index += 1) {
    const token = argv[index];
    if (token === "--root") args.root = resolve(argv[++index]);
    else if (token === "--tag") args.tag = argv[++index];
    else if (token === "--sha") args.sha = argv[++index];
    else if (token === "--docker-digest") args.dockerDigest = argv[++index];
    else if (token === "--checksums-file") args.checksumsFile = resolve(argv[++index]);
    else if (token === "--output") args.output = resolve(argv[++index]);
    else if (token === "--help" || token === "-h") {
      console.log(
        "Usage: node scripts/release/render-release-notes.mjs --tag vX.Y.Z --sha SHA --docker-digest sha256:... --checksums-file FILE --output FILE [--root DIR]",
      );
      process.exit(0);
    } else {
      throw new Error(`Unknown argument: ${token}`);
    }
  }
  if (!args.tag) throw new Error("--tag vX.Y.Z is required");
  if (!args.sha) throw new Error("--sha is required");
  if (!args.output) throw new Error("--output is required");
  return args;
}

function main() {
  const args = parseArgs(process.argv.slice(2));
  const metadata = readProjectMetadata(args.root);
  const validated = validateReleaseMetadata({
    tag: args.tag,
    workspaceVersion: metadata.workspaceVersion,
    packages: metadata.packages,
    sdkVersion: metadata.sdkVersion,
    changelog: metadata.changelog,
  });
  const section = parseChangelogSection(metadata.changelog, validated.version);
  const digest = args.dockerDigest
    ? args.dockerDigest.startsWith("sha256:")
      ? args.dockerDigest
      : `sha256:${args.dockerDigest}`
    : "not published in this dry run";
  let archiveName = `kasitek-execution-${args.tag}-x86_64-unknown-linux-gnu.tar.gz`;
  let binarySha = "see SHA256SUMS.txt";
  if (args.checksumsFile) {
    const checksumLines = readFileSync(args.checksumsFile, "utf8")
      .trim()
      .split(/\r?\n/)
      .filter(Boolean);
    if (checksumLines.length === 0) throw new Error(`checksum file is empty: ${args.checksumsFile}`);
    const first = /^([0-9a-f]{64})\s+\*?(.+)$/.exec(checksumLines[0]);
    if (!first) throw new Error(`invalid checksum line in ${args.checksumsFile}`);
    binarySha = first[1];
    archiveName = first[2];
  }
  const contractSource = readFileSync(join(args.root, "crates/kasitek-execution-contracts/src/protocol.rs"), "utf8");
  const schemaSource = readFileSync(join(args.root, "crates/kasitek-execution-contracts/src/execution.rs"), "utf8");
  const protocolMatch = /pub const PROTOCOL_VERSION:\s*u32\s*=\s*(\d+);/.exec(contractSource);
  const schemaMatch = /pub const EXECUTION_SCHEMA_VERSION:\s*u32\s*=\s*(\d+);/.exec(schemaSource);
  if (!protocolMatch || !schemaMatch) {
    throw new Error("could not read PROTOCOL_VERSION and EXECUTION_SCHEMA_VERSION from contracts source");
  }
  const lines = [
    `# KasiTek Execution ${args.tag}`,
    "",
    section.body,
    "",
    "## Release metadata",
    "",
    `- Source commit: \`${args.sha}\``,
    `- Release tag: \`${args.tag}\``,
    `- Rust workspace/crates version: \`${validated.version}\``,
    `- Rust publishable crates: ${validated.rust_publishable_crates.map((name) => `\`${name}\``).join(", ")}`,
    `- TypeScript SDK: \`@kasitek/execution-client@${validated.sdk_version}\``,
    `- Binary archive: \`${archiveName}\``,
    `- Binary SHA-256: \`${binarySha}\``,
    `- Container image: \`ghcr.io/kasitek-labs/execution@${digest}\``,
    "- Container provenance: GitHub Actions build provenance attestation",
    `- Engine protocol version: \`${protocolMatch[1]}\`; execution schema version: \`${schemaMatch[1]}\``,
    "",
  ];
  const body = lines.join("\n");
  if (body.includes("{{") || !body.includes(args.sha)) {
    throw new Error("rendered release notes are incomplete");
  }
  writeFileSync(args.output, body);
  console.log(`Rendered release notes to ${args.output} (${readFileSync(args.output, "utf8").length} bytes)`);
}

try {
  main();
} catch (error) {
  console.error(error.message);
  process.exit(1);
}

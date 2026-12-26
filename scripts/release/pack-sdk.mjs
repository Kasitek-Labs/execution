#!/usr/bin/env node
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";

function run(command, args, options = {}) {
  const result = spawnSync(command, args, { encoding: "utf8", ...options });
  if (result.status !== 0) {
    const detail = [result.stdout, result.stderr].filter(Boolean).join("\n");
    throw new Error(`${command} ${args.join(" ")} failed${detail ? `:\n${detail}` : ""}`);
  }
  return result.stdout;
}

function parseArgs(argv) {
  const args = { root: process.cwd(), outDir: null };
  for (let index = 0; index < argv.length; index += 1) {
    const token = argv[index];
    if (token === "--root") args.root = resolve(argv[++index]);
    else if (token === "--out-dir") args.outDir = resolve(argv[++index]);
    else if (token === "--help" || token === "-h") {
      console.log("Usage: node scripts/release/pack-sdk.mjs [--root DIR] [--out-dir DIR]");
      process.exit(0);
    } else {
      throw new Error(`Unknown argument: ${token}`);
    }
  }
  if (!args.outDir) args.outDir = join(args.root, "release-artifacts");
  return args;
}

function main() {
  const args = parseArgs(process.argv.slice(2));
  const sdkDir = join(args.root, "sdk/typescript");
  const sdkPackage = JSON.parse(readFileSync(join(sdkDir, "package.json"), "utf8"));
  if (!existsSync(join(sdkDir, "dist/index.js"))) {
    throw new Error("sdk/typescript/dist/index.js is missing; run pnpm build in sdk/typescript before packing");
  }
  mkdirSync(args.outDir, { recursive: true });
  const previous = new Set(readdirSync(args.outDir).filter((name) => name.endsWith(".tgz")));
  const packedOutput = run("pnpm", ["pack", "--pack-destination", args.outDir], { cwd: sdkDir });
  const packedPath = packedOutput
    .trim()
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter(Boolean)
    .pop();
  let tarballName = packedPath ? packedPath.split(/[\\/]/).pop() : null;
  let tarballPath = join(args.outDir, tarballName ?? "");
  if (!tarballName || !existsSync(tarballPath)) {
    const created = readdirSync(args.outDir).filter((name) => name.endsWith(".tgz") && !previous.has(name));
    if (created.length !== 1) throw new Error(`pnpm pack did not create one tarball in ${args.outDir}`);
    tarballName = created[0];
    tarballPath = join(args.outDir, tarballName);
  }

  const listing = run("tar", ["-tzf", tarballPath]);
  for (const required of ["package/package.json", "package/dist/index.js", "package/README.md", "package/LICENSE"]) {
    if (!listing.split(/\r?\n/).includes(required)) {
      throw new Error(`packed SDK tarball ${tarballName} is missing ${required}`);
    }
  }

  const digest = createHash("sha256").update(readFileSync(tarballPath)).digest("hex");
  writeFileSync(join(args.outDir, "SDK_SHA256SUMS.txt"), `${digest}  ${tarballName}\n`);

  const tempDir = mkdtempSync(join(tmpdir(), "kasitek-execution-sdk-pack-"));
  try {
    run(
      "npm",
      ["install", "--prefix", tempDir, "--ignore-scripts", "--no-audit", "--no-fund", "--legacy-peer-deps", tarballPath],
      { cwd: tempDir },
    );
    const smokePath = join(tempDir, "check-packed-sdk.mjs");
    writeFileSync(
      smokePath,
      [
        'import { EngineClient, PROTOCOL_VERSION, DurableExecutionAdapter } from "@kasitek/execution-client";',
        'if (typeof EngineClient !== "function") throw new Error("EngineClient export missing");',
        'if (typeof DurableExecutionAdapter !== "function") throw new Error("DurableExecutionAdapter export missing");',
        'if (PROTOCOL_VERSION !== 1) throw new Error("unexpected PROTOCOL_VERSION");',
        `console.log("packed SDK import ok: ${sdkPackage.name}@${sdkPackage.version}");`,
      ].join("\n") + "\n",
    );
    console.log(run(process.execPath, [smokePath], { cwd: tempDir }).trim());
  } finally {
    rmSync(tempDir, { recursive: true, force: true });
  }
  console.log(`Packed ${sdkPackage.name}@${sdkPackage.version}: ${tarballPath}`);
  console.log(`SHA-256: ${digest}`);
}

try {
  main();
} catch (error) {
  console.error(error.message);
  process.exit(1);
}

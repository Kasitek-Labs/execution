#!/usr/bin/env node
import { appendFileSync, readFileSync } from "node:fs";
import { resolve } from "node:path";

const FAILED_CONCLUSIONS = new Set([
  "failure",
  "cancelled",
  "timed_out",
  "action_required",
  "startup_failure",
  "stale",
]);
const PENDING_STATUSES = new Set(["queued", "in_progress", "waiting", "requested", "pending"]);

export function evaluateCiResults({ runs, sha, required }) {
  // Only the newest run may satisfy the release gate; old success cannot mask a newer failure.
  const exactRuns = runs.filter((run) => run.head_sha === sha)
    .sort((a, b) => Number(b.id ?? 0) - Number(a.id ?? 0)).slice(0, 1);
  const satisfied = [];
  const failed = [];
  const pending = [];
  const missing = [];

  for (const jobName of required) {
    const matchingJobs = [];
    const runForJob = [];
    for (const run of exactRuns) {
      const jobs = Array.isArray(run.jobs) ? run.jobs : [];
      const matching = jobs.filter((job) => job.name === jobName);
      if (matching.length > 0) {
        matchingJobs.push(...matching.map((job) => ({ ...job, runStatus: run.status, runConclusion: run.conclusion })));
        runForJob.push(run);
      } else if (run.status !== "completed" || FAILED_CONCLUSIONS.has(run.conclusion)) {
        runForJob.push(run);
      }
    }

    if (matchingJobs.some((job) => job.conclusion === "success")) {
      satisfied.push(jobName);
      continue;
    }
    if (
      matchingJobs.some((job) => PENDING_STATUSES.has(job.status) || job.conclusion === null || job.conclusion === undefined) ||
      runForJob.some((run) => PENDING_STATUSES.has(run.status) || run.status !== "completed" || run.conclusion === null || run.conclusion === undefined)
    ) {
      pending.push(jobName);
      continue;
    }
    if (
      matchingJobs.some((job) => FAILED_CONCLUSIONS.has(job.conclusion) || (job.status === "completed" && job.conclusion !== "success" && job.conclusion !== "skipped")) ||
      runForJob.some((run) => FAILED_CONCLUSIONS.has(run.conclusion))
    ) {
      failed.push(jobName);
      continue;
    }
    missing.push(jobName);
  }

  let status = "reused";
  if (failed.length > 0) status = "failed";
  else if (pending.length > 0) status = "pending";
  else if (missing.length > 0) status = "missing";
  if (satisfied.length === 0 && exactRuns.length === 0) {
    status = "missing";
    missing.splice(0, missing.length, ...required.filter((job) => !satisfied.includes(job)));
  }
  return { status, sha, required, exactRunCount: exactRuns.length, satisfied, failed, pending, missing };
}

async function githubRequest(url, token) {
  const response = await fetch(url, {
    headers: {
      Accept: "application/vnd.github+json",
      Authorization: `Bearer ${token}`,
      "X-GitHub-Api-Version": "2022-11-28",
      "User-Agent": "kasitek-execution-release-ci-check",
    },
  });
  if (!response.ok) {
    const body = await response.text();
    throw new Error(`GitHub API ${url} failed with ${response.status}: ${body.slice(0, 500)}`);
  }
  return response.json();
}

export async function fetchWorkflowRuns({ repository, workflow, sha, token, apiUrl = "https://api.github.com" }) {
  const runs = [];
  const encodedWorkflow = encodeURIComponent(workflow);
  const encodedSha = encodeURIComponent(sha);
  const url = `${apiUrl}/repos/${repository}/actions/workflows/${encodedWorkflow}/runs?head_sha=${encodedSha}&per_page=100`;
  const payload = await githubRequest(url, token);
  for (const run of payload.workflow_runs ?? []) {
    if (run.head_sha !== sha) continue;
    if (run.path && !run.path.endsWith(`/${workflow}`)) continue;
    const jobsPayload = await githubRequest(`${apiUrl}/repos/${repository}/actions/runs/${run.id}/jobs?per_page=100`, token);
    runs.push({
      id: run.id,
      head_sha: run.head_sha,
      status: run.status,
      conclusion: run.conclusion,
      event: run.event,
      path: run.path,
      jobs: (jobsPayload.jobs ?? []).map((job) => ({
        name: job.name,
        status: job.status,
        conclusion: job.conclusion,
      })),
    });
  }
  return runs;
}

function parseArgs(argv) {
  const args = {
    repository: process.env.GITHUB_REPOSITORY ?? "",
    sha: "",
    workflow: "ci.yml",
    required: "",
    fixture: null,
    token: process.env.GH_TOKEN ?? process.env.GITHUB_TOKEN ?? "",
    output: null,
    apiUrl: process.env.GITHUB_API_URL ?? "https://api.github.com",
  };
  for (let index = 0; index < argv.length; index += 1) {
    const token = argv[index];
    if (token === "--repo") args.repository = argv[++index];
    else if (token === "--sha") args.sha = argv[++index];
    else if (token === "--workflow") args.workflow = argv[++index];
    else if (token === "--required") args.required = argv[++index];
    else if (token === "--fixture") args.fixture = resolve(argv[++index]);
    else if (token === "--output") args.output = argv[++index];
    else if (token === "--help" || token === "-h") {
      console.log(
        "Usage: node scripts/release/check-ci.mjs --sha SHA --required test,postgres,typescript,deny [--repo OWNER/REPO] [--workflow ci.yml] [--fixture FILE] [--output FILE]",
      );
      process.exit(0);
    } else {
      throw new Error(`Unknown argument: ${token}`);
    }
  }
  args.required = args.required.split(",").map((item) => item.trim()).filter(Boolean);
  if (!args.sha) throw new Error("--sha is required");
  if (args.required.length === 0) throw new Error("--required must list at least one CI job");
  if (!args.fixture && (!args.repository || !args.token)) {
    throw new Error("GitHub mode requires --repo (or GITHUB_REPOSITORY) and GH_TOKEN/GITHUB_TOKEN");
  }
  return args;
}

async function main() {
  const args = parseArgs(process.argv.slice(2));
  let runs;
  if (args.fixture) {
    const payload = JSON.parse(readFileSync(args.fixture, "utf8"));
    runs = Array.isArray(payload) ? payload : payload.runs ?? payload.workflow_runs ?? [];
  } else {
    runs = await fetchWorkflowRuns({
      repository: args.repository,
      workflow: args.workflow,
      sha: args.sha,
      token: args.token,
      apiUrl: args.apiUrl,
    });
  }
  const result = evaluateCiResults({ runs, sha: args.sha, required: args.required });
  if (args.output) {
    appendFileSync(
      args.output,
      [
        `ci_status=${result.status}`,
        `satisfied_checks=${result.satisfied.join(",")}`,
        `failed_checks=${result.failed.join(",")}`,
        `pending_checks=${result.pending.join(",")}`,
        `missing_checks=${result.missing.join(",")}`,
      ].join("\n") + "\n",
    );
  }
  if (result.status === "failed") {
    throw new Error(
      `Required CI checks failed for release commit ${args.sha}: ${result.failed.join(", ")}. Publication is blocked; rerun the failed CI workflow on this exact commit and rerun the release, or release a new commit.`,
    );
  }
  if (result.status === "pending") {
    throw new Error(
      `Required CI checks are still running for release commit ${args.sha}: ${result.pending.join(", ")}. Wait for existing CI to finish before releasing; do not duplicate the run.`,
    );
  }
  if (result.status === "reused") {
    console.log(`Reusing existing successful CI results for ${args.sha}: ${result.satisfied.join(", ")}`);
  } else {
    console.log(
      `Exact-commit CI results missing for ${args.sha}: ${result.missing.join(", ")}. The release workflow will run each missing check once.`,
    );
  }
}

if (process.argv[1] && resolve(process.argv[1]) === resolve(new URL(import.meta.url).pathname)) {
  main().catch((error) => {
    console.error(error.message);
    process.exit(1);
  });
}

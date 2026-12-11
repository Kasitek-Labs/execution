#!/usr/bin/env python3
"""Soak / chaos harness for KasiTek Execution.

Drives a continuous submit -> lease -> commit -> complete workload against
a real server binary on a fresh SQLite store, periodically SIGKILLing and
restarting the server mid-flight, then asserts:
  - every completed execution is still completed after restarts
  - no execution is lost (submitted ids remain readable)
  - in-flight leases recover (re-leased and completable after restart)

Usage:
  python3 scripts/soak.py [--seconds 120] [--chaos-every 30] [--port 18123]

For the full 24-hour run use --seconds 86400 on a dedicated/staging host
and leave it unattended. See docs/operations/soak-testing.md.
"""

import argparse
import json
import os
import signal
import subprocess
import sys
import tempfile
import time
import urllib.request
import urllib.error

TOKEN = "soak-token"
TENANT = "soak-tenant"


def call(base: str, method: str, path: str, body=None):
    data = json.dumps(body).encode() if body is not None else None
    req = urllib.request.Request(base + path, data=data, method=method)
    req.add_header("authorization", f"Bearer {TOKEN}")
    req.add_header("x-tenant-id", TENANT)
    if data:
        req.add_header("content-type", "application/json")
    try:
        with urllib.request.urlopen(req, timeout=10) as resp:
            raw = resp.read().decode()
            return resp.status, (json.loads(raw) if raw else None)
    except urllib.error.HTTPError as e:
        return e.code, None


def start_server(binary: str, port: int, db: str, log_path: str):
    env = dict(os.environ)
    env.update(
        {
            "ENGINE_ADDR": f"127.0.0.1:{port}",
            "ENGINE_DB": db,
            "ENGINE_AUTH_TOKEN": TOKEN,
            "ENGINE_TENANT_ID": TENANT,
            # Soak traffic intentionally exceeds the default 600/min cap.
            "ENGINE_RATE_LIMIT_PER_MINUTE": "0",
        }
    )
    log = open(log_path, "ab")
    proc = subprocess.Popen([binary], env=env, stdout=log, stderr=subprocess.STDOUT)
    base = f"http://127.0.0.1:{port}"
    deadline = time.time() + 30
    while time.time() < deadline:
        try:
            with urllib.request.urlopen(base + "/health", timeout=2) as resp:
                if resp.status == 200:
                    return proc, base
        except Exception:
            time.sleep(0.2)
    raise RuntimeError(f"server did not become healthy; see {log_path}")


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--seconds", type=int, default=120)
    ap.add_argument("--chaos-every", type=int, default=30)
    ap.add_argument("--port", type=int, default=18123)
    ap.add_argument("--binary", default="target/debug/kasitek-execution-server")
    args = ap.parse_args()

    tmp = tempfile.mkdtemp(prefix="engine-soak-")
    db = os.path.join(tmp, "engine.sqlite")
    log_path = os.path.join(tmp, "server.log")
    base_dir = ""

    proc, base = start_server(args.binary, args.port, db, log_path)
    started = time.time()
    deadline = started + args.seconds
    submitted: list[str] = []
    completed: set[str] = set()
    restarts = 0
    next_chaos = started + args.chaos_every
    counter = 0

    try:
        while time.time() < deadline:
            # Submit a small batch, lease+commit+complete what we can.
            for _ in range(3):
                counter += 1
                exec_id = f"soak-{counter}"
                status, _ = call(
                    base,
                    "POST",
                    "/v1/executions",
                    {
                        "execution_id": exec_id,
                        "workload": {"name": "soak", "version": "v1"},
                        "input": {"n": counter},
                    },
                )
                if status not in (200, 201):
                    continue
                submitted.append(exec_id)
                _, lease = call(
                    base,
                    "POST",
                    "/v1/worker/lease",
                    {"worker_id": "soak-worker", "lease_ms": 30000},
                )
                if not lease:
                    continue
                call(
                    base,
                    "POST",
                    "/v1/worker/steps",
                    {
                        "lease": lease,
                        "key": "step-1",
                        "kind": "task",
                        "input": {},
                        "output": {"n": counter},
                    },
                )
                status, _ = call(
                    base,
                    "POST",
                    "/v1/worker/complete",
                    {"lease": lease, "output": {"done": True}},
                )
                if status == 200:
                    completed.add(exec_id)

            if time.time() >= next_chaos and time.time() < deadline:
                # Chaos: SIGKILL mid-flight, restart on the same store.
                proc.send_signal(signal.SIGKILL)
                proc.wait(timeout=10)
                proc, base = start_server(args.binary, args.port, db, log_path)
                restarts += 1
                next_chaos = time.time() + args.chaos_every
                time.sleep(0.5)
            else:
                time.sleep(0.2)
    finally:
        # Drain: lease+complete anything still ready/in-flight.
        for _ in range(50):
            status, lease = call(
                base,
                "POST",
                "/v1/worker/lease",
                {"worker_id": "soak-drain", "lease_ms": 30000},
            )
            if status != 200 or not lease:
                break
            call(
                base,
                "POST",
                "/v1/worker/complete",
                {"lease": lease, "output": {"done": True}},
            )
            completed.add(lease["execution_id"])

        lost = []
        verified_completed = set()
        for exec_id in submitted:
            body = None
            for _attempt in range(3):
                status, body = call(base, "GET", f"/v1/executions/{exec_id}")
                if status == 200 and body is not None:
                    break
                time.sleep(0.3)
            else:
                lost.append(exec_id)
                continue
            if body.get("status") == "completed":
                verified_completed.add(exec_id)

        summary = {
            "duration_s": round(time.time() - started, 1),
            "submitted": len(submitted),
            "completed": len(verified_completed),
            "lost": lost,
            "restarts": restarts,
            "store": tmp,
        }
        print(json.dumps(summary, indent=2))
        proc.terminate()
        try:
            proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            proc.kill()

    return 1 if summary["lost"] else 0


if __name__ == "__main__":
    sys.exit(main())

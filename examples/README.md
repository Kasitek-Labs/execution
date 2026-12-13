# Examples

Run one durable job against the engine over HTTP. You act as the worker: you
submit an execution, take a lease, commit a step to the journal, complete under
that lease, and read the stored result back. No SDK, model key, or external
service is involved.

## Prerequisites

- Rust 1.91 or newer with `cargo`
- Bash (the commands use an array for the repeated headers)
- `curl` and `jq`

The commands below run from a checkout of this repository, in the `execution`
directory.

## Terminal A: start the engine

Create a disposable directory, then start the server on the loopback interface
with a SQLite file inside it:

```bash
cd execution
RUN_DIR=$(mktemp -d /tmp/kasitek-execution-XXXXXX)
echo "$RUN_DIR"

ENGINE_ADDR=127.0.0.1:8080 \
ENGINE_DB="$RUN_DIR/engine.sqlite" \
ENGINE_AUTH_TOKEN=dev-token \
ENGINE_TENANT_ID=default \
  cargo run -p kasitek-execution-server
```

The first build takes a few minutes. When it is listening, the server prints:

```text
using SQLite store at /tmp/kasitek-execution-AbCdEf/engine.sqlite
kasitek-execution-server listening on 127.0.0.1:8080
```

`dev-token` is a development bearer token. The tenant is sent separately as
`x-tenant-id`. Both are required on every request below.

Leave this terminal running. If port 8080 is already in use, pick another
loopback port with `ENGINE_ADDR` and set `BASE` to match in Terminal B.

## Terminal B: run one job

Leave Terminal A running and open a second shell:

```bash
cd execution
export BASE=http://127.0.0.1:8080
AUTH=(-H 'authorization: Bearer dev-token' -H 'x-tenant-id: default')

EXEC_ID="demo-$(date +%s)"
```

`$EXEC_ID` is a synthetic identifier. Reusing it is the failure shown below, so
print it and use a new one for a new run.

### 1. Submit

```bash
curl -sS "${AUTH[@]}" -H 'content-type: application/json' \
  -X POST "$BASE/v1/executions" \
  --data "{\"execution_id\":\"$EXEC_ID\",\"workload\":{\"name\":\"demo\",\"version\":\"v1\"},\"input\":{\"prompt\":\"hello\"}}" \
  | jq '{id,status}'
```

```json
{
  "id": "demo-1755512345",
  "status": "ready"
}
```

A new execution starts `ready`. It is not leased to anyone yet.

### 2. Take a lease

```bash
LEASE=$(curl -sS "${AUTH[@]}" -H 'content-type: application/json' \
  -X POST "$BASE/v1/worker/lease" \
  --data '{"worker_id":"demo-worker","lease_ms":30000}')
echo "$LEASE" | jq .
```

```json
{
  "execution_id": "demo-1755512345",
  "attempt_id": "demo-1755512345:a1",
  "worker_id": "demo-worker",
  "fencing_token": 1,
  "expires_at": 1755512375480
}
```

`lease_ms` is the ownership window. `fencing_token` and `expires_at` are JSON
numbers, not strings, and the lease body is echoed back to the engine on every
later call. Keep the fields intact:

```bash
echo "$LEASE" | jq -e '.execution_id != null'
LEASE_JSON=$(echo "$LEASE" | jq '{execution_id, attempt_id, worker_id, fencing_token, expires_at}')
```

If the printed `execution_id` is not your `$EXEC_ID`, the engine leased a
different ready execution. Complete it, or start over with a fresh database.

### 3. Record progress

Commit one step. Re-committing the same key with the same kind returns the
stored record instead of running anything twice:

```bash
curl -sS "${AUTH[@]}" -H 'content-type: application/json' \
  -X POST "$BASE/v1/worker/steps" \
  --data "$(jq -cn --argjson lease "$LEASE_JSON" \
    '{lease:$lease,key:"model-1",kind:"model",input:{},output:{text:"hello"}}')" \
  | jq '{key,kind,fencing_token,output}'
```

```json
{
  "key": "model-1",
  "kind": "model",
  "fencing_token": 1,
  "output": {
    "text": "hello"
  }
}
```

### 4. Complete under the lease

```bash
curl -sS "${AUTH[@]}" -H 'content-type: application/json' \
  -X POST "$BASE/v1/worker/complete" \
  --data "$(jq -cn --argjson lease "$LEASE_JSON" '{lease:$lease,output:{done:true}}')" \
  | jq '{id,status,result}'
```

```json
{
  "id": "demo-1755512345",
  "status": "completed",
  "result": {
    "done": true
  }
}
```

### 5. Read the execution back

```bash
curl -sS "${AUTH[@]}" "$BASE/v1/executions/$EXEC_ID" | jq '{id,status,result,steps:(.steps|keys)}'
curl -sS "${AUTH[@]}" "$BASE/v1/executions/$EXEC_ID" \
  | jq -e '.status == "completed" and .result.done == true'
```

```json
{
  "id": "demo-1755512345",
  "status": "completed",
  "result": {
    "done": true
  },
  "steps": [
    "model-1"
  ]
}
```

```text
true
```

`jq -e` exits 0 when the assertion holds and 1 when it does not, so a script can
gate on it.

### Optional: read the event log

The events endpoint replays the stored journal and then ends the response.
`head` keeps the output short; it also bounds the command if you point it at a
stream that stays open:

```bash
curl -sN "${AUTH[@]}" "$BASE/v1/executions/$EXEC_ID/events" | head -n 20
```

```text
id: 1
event: execution
data: {"type":"accepted","execution_id":"demo-1755512345","at":1755512345410}

id: 2
event: execution
data: {"type":"ready","execution_id":"demo-1755512345","at":1755512345410}

id: 3
event: execution
data: {"type":"leased","execution_id":"demo-1755512345","attempt_id":"demo-1755512345:a1","worker_id":"demo-worker","fencing_token":1,"expires_at":1755512375480,"at":1755512345420}
...
```

## When the lease is empty

A lease request returns HTTP 200 with the JSON body `null` when no execution is
ready for that worker. Nothing failed:

```bash
curl -sS "${AUTH[@]}" -H 'content-type: application/json' \
  -X POST "$BASE/v1/worker/lease" \
  --data '{"worker_id":"demo-worker","lease_ms":30000}' | jq .
```

```text
null
```

Common causes: the job is already leased to another attempt, it already
completed, or it is waiting on an approval, timer, or signal. Check the status
before polling again:

```bash
curl -sS "${AUTH[@]}" "$BASE/v1/executions/$EXEC_ID" | jq -r .status
```

On this SQLite setup only executions in `ready` are leased.

## Common failures

### Submitting an existing execution ID

Submission is not an upsert. Reusing an ID returns HTTP 409:

```bash
curl -sS "${AUTH[@]}" -H 'content-type: application/json' \
  -X POST "$BASE/v1/executions" \
  --data "{\"execution_id\":\"$EXEC_ID\",\"workload\":{\"name\":\"demo\",\"version\":\"v1\"},\"input\":{\"prompt\":\"hello\"}}" \
  | jq .
```

```json
{
  "error": {
    "code": "CONFLICT",
    "message": "conflict: execution demo-1755512345 already exists"
  }
}
```

Generate a new `EXEC_ID`, or pass `idempotency_key` and an identical workload and
input to get the original execution back instead of an error.

### Working past the lease deadline

A lease lasts `lease_ms` (30000 here). After it expires, writes under that lease
fail with HTTP 409 and keep the execution in `running` until the server ticks:

```bash
# 31 seconds after the lease, in Terminal B
curl -sS "${AUTH[@]}" -H 'content-type: application/json' \
  -X POST "$BASE/v1/worker/steps" \
  --data "$(jq -cn --argjson lease "$LEASE_JSON" \
    '{lease:$lease,key:"late",kind:"task",input:{},output:{}}')" | jq .
```

```json
{
  "error": {
    "code": "LEASE_EXPIRED",
    "message": "lease expired"
  }
}
```

To recover, requeue the execution. The default retry backoff is one second, so
tick once to expire the attempt, wait, then tick again to make it ready:

```bash
curl -sS "${AUTH[@]}" -X POST "$BASE/v1/admin/tick" | jq -c '[.[].type]'
sleep 1.5
curl -sS "${AUTH[@]}" -X POST "$BASE/v1/admin/tick" | jq -c '[.[].type]'
```

```text
["lease_expired","retry_scheduled"]
["ready"]
```

Requesting a new lease then returns a new attempt with a higher fencing token:

```json
{
  "execution_id": "demo-1755512345",
  "attempt_id": "demo-1755512345:a2",
  "worker_id": "demo-worker",
  "fencing_token": 2,
  "expires_at": 1755512382100
}
```

Use that new lease for the step and completion. The expired lease still fails,
now with `STALE_ATTEMPT`, so a slow worker cannot overwrite the new attempt's
journal.

## Inspect the run

The inspector page at `http://127.0.0.1:8080/ui` is served without
authentication, so it loads before you are authorized. Its API calls are not:
`GET /v1/executions` without a bearer token returns 401. Enter `dev-token` in
the API token field, keep the tenant as `default`, and click Connect; the run
list loads. The inspector keeps both values in browser local storage.

`GET /metrics` is unauthenticated and returns process counters; `GET /health`
returns an empty 200.

## Stop and clean up

In Terminal A, press Ctrl-C and wait for the process to exit. Then remove only
the directory this run created, with a guard so a mistyped value cannot delete
anything else:

```bash
case "$RUN_DIR" in
  */kasitek-execution-*) rm -rf -- "$RUN_DIR" && echo "removed $RUN_DIR" ;;
  *) echo "refusing to remove: $RUN_DIR" ;;
esac
```

In Terminal B, clear the variables when you are done:

```bash
unset BASE EXEC_ID LEASE LEASE_JSON AUTH
```

A completed run needs no server; the journal lives in the SQLite file you just
deleted. To repeat the example, start again from a new `mktemp -d`.

## Optional: a TypeScript agent worker

This page uses HTTP directly so the lease and journal stay visible. For a
worker written in TypeScript with the `DurableExecutionAdapter`, including a
crash-and-resume test, see [`../sdk/typescript/README.md`](../sdk/typescript/README.md).

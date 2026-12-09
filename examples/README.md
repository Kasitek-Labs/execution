# Examples

Start the server with a SQLite database:

```bash
ENGINE_ADDR=127.0.0.1:8080 ENGINE_DB=/tmp/engine.sqlite \
  ENGINE_AUTH_TOKEN=dev-token ENGINE_TENANT_ID=default \
  cargo run -p kasitek-execution-server
```

The examples use `jq` to pull values out of responses.

```bash
BASE=http://127.0.0.1:8080
AUTH=(-H 'authorization: Bearer dev-token' -H 'x-tenant-id: default')

curl -s "${AUTH[@]}" -H 'content-type: application/json' \
  -X POST "$BASE/v1/executions" \
  --data '{"execution_id":"demo-1","workload":{"name":"demo","version":"v1"},"input":{"prompt":"hello"}}'

LEASE=$(curl -s "${AUTH[@]}" -H 'content-type: application/json' \
  -X POST "$BASE/v1/worker/lease" \
  --data '{"worker_id":"demo-worker","lease_ms":30000}')
echo "$LEASE" | jq .

EXEC=$(echo "$LEASE" | jq -r .execution_id)
ATTEMPT=$(echo "$LEASE" | jq -r .attempt_id)
WORKER=$(echo "$LEASE" | jq -r .worker_id)
FENCING=$(echo "$LEASE" | jq -r .fencing_token)
EXPIRES=$(echo "$LEASE" | jq -r .expires_at)

curl -s "${AUTH[@]}" -H 'content-type: application/json' \
  -X POST "$BASE/v1/worker/steps" \
  --data "{\"lease\":{\"execution_id\":\"$EXEC\",\"attempt_id\":\"$ATTEMPT\",\"worker_id\":\"$WORKER\",\"fencing_token\":$FENCING,\"expires_at\":$EXPIRES},\"key\":\"model-1\",\"kind\":\"model\",\"input\":{},\"output\":{\"text\":\"hello\"}}"

curl -s "${AUTH[@]}" -H 'content-type: application/json' \
  -X POST "$BASE/v1/worker/complete" \
  --data "{\"lease\":{\"execution_id\":\"$EXEC\",\"attempt_id\":\"$ATTEMPT\",\"worker_id\":\"$WORKER\",\"fencing_token\":$FENCING,\"expires_at\":$EXPIRES},\"output\":{\"done\":true}}"

curl -s "${AUTH[@]}" "$BASE/v1/executions/demo-1" | jq .
curl -sN "${AUTH[@]}" "$BASE/v1/executions/demo-1/events" | head
curl -s "$BASE/metrics" | head
```

Open `http://127.0.0.1:8080/ui` for the inspector.

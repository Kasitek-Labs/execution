# Hard-separated deployment blueprint

The supported production model is **one engine per tenant**: one engine
deployment, its own PostgreSQL database, its own keys, and its own workers.
There is no shared multi-tenant engine. This page is the repeatable shape
for provisioning one tenant; the [Helm chart](../../charts/execution/README.md)
implements it.

## Shape

```text
namespace: engine-<tenant>
├─ Deployment engine            (replicas ≥1; >1 requires PostgreSQL)
├─ Service engine:8080          (ClusterIP; front with your ingress TLS)
├─ PostgreSQL 16                (in-cluster chart option, or external)
├─ Secret engine-secrets        (auth token, worker secret, database URL,
│                                tenant payload key(s))
└─ Workers                      (your app tier — lease/commit/complete
                                 over the HTTP/worker protocol)
```

SQLite (`persistence.enabled`) is for single-node/local installs only and
does not scale past one replica.

## Provision

1. **Secrets** (never commit values):

   ```bash
   kubectl create namespace engine-<tenant>   # or use --create-namespace at install
   kubectl create secret generic engine-secrets -n engine-<tenant> \
     --from-literal=auth-token="$(openssl rand -hex 32)" \
     --from-literal=worker-secret="$(openssl rand -hex 32)" \
     --from-literal=database-url="postgres://engine:<password>@<db-host>:5432/engine" \
     --from-literal=tenant-key="$(openssl rand -hex 32)"
   ```

2. **Install:**

   ```bash
   helm install engine charts/execution -n engine-<tenant> --create-namespace
   # bundled PostgreSQL instead of external:
   #   --set postgres.enabled=true --set postgres.password=<strong-password>
   ```

3. **Health checks:**

   ```bash
   kubectl -n engine-<tenant> get pods
   curl -s http://<engine>/health   # 200
   curl -s http://<engine>/ready    # 200 = store reachable
   curl -s http://<engine>/metrics  # counters incrementing
   ```

4. **Smoke execution** (submit → lease → commit → complete):

   ```bash
   curl -s -X POST http://<engine>/v1/executions \
     -H "authorization: Bearer $AUTH_TOKEN" -H "x-tenant-id: <tenant>" \
     -H 'content-type: application/json' \
     -d '{"execution_id":"smoke-1","workload":{"name":"agent","version":"v1"},"input":{"q":"hi"}}'
   # lease via your worker, commit a step, then complete.
   # GET /v1/executions/smoke-1 must show completed.
   ```

   The CLI opens a SQLite file only, so it cannot drive a PostgreSQL
   deployment. Use a worker, the SDKs, or `curl` against the HTTP API.

## Upgrade and rollback

```bash
helm upgrade engine charts/execution -n engine-<tenant>
helm rollback engine -n engine-<tenant>     # previous revision
```

Schema/protocol notes: persisted execution state carries `schema_version` and
is normalized on load. Tables are created when missing; there is no
`ALTER`-based table migration in this release. A newer binary rejecting older
state (or vice versa) surfaces `UNSUPPORTED_SCHEMA_VERSION` (422) — roll
**forward**, not back past a schema bump. Back up before upgrades
([backup/restore](backup-restore.md)).

## Backups, monitoring, teardown

- Backups: `scripts/backup.sh` (see [backup/restore](backup-restore.md));
  schedule per tenant, verify with `scripts/drill.sh` practice.
- Monitoring: scrape `/metrics`, import `observability/` dashboards,
  load `observability/prometheus-alerts.yaml`; actions in
  [runbooks](runbooks.md).
- Retention: `scripts/retention.sh` or `POST /v1/admin/purge`.
- Teardown: export anything retained first, then
  `helm uninstall engine -n engine-<tenant>`. With SQLite
  (`persistence.enabled`), the chart's PVC is a release resource and is
  deleted with the release. With the bundled PostgreSQL, the StatefulSet's
  volume claims are not part of the release and survive uninstall. List them
  with `kubectl -n engine-<tenant> get pvc`, then delete the PostgreSQL data
  claim (named `data-<fullname>-postgres-0`) and any other tenant volumes
  explicitly. Delete the Secret too. There is no soft-delete; a deleted store
  is gone.

## Exercise log

- **2026-12-10 — binary-level exercise** (no cluster available):
  fresh SQLite store → server start → `/health`+`/ready` 200 → submit
  `bp-1` → lease → complete via API → **SIGKILL** the server → restart on
  the same store → `GET /v1/executions/bp-1` shows `completed`,
  `schema_version: 1`. Completed work survives an abrupt kill.
- **Helm path**: not yet exercised against a live cluster (no
  helm/kubectl in the exercise environment). Run `helm lint` +
  `helm template` and a kind/k3s install before first production use;
  record the result here.

# KasiTek Execution Helm chart

One release per tenant (hard-separated model: own engine, own database,
own keys). See [the deployment blueprint](../../docs/operations/deployment-blueprint.md)
for the full deployment shape and teardown steps.

The chart has **not** been installed against a live cluster in this
repository's exercise log. Run `helm lint`, `helm template`, and a kind/k3s
install before first production use.

## Install

```bash
# 1. Create the namespace and secrets out-of-band (never commit these values).
#    For external PostgreSQL, database-url is required.
kubectl create namespace engine
kubectl create secret generic engine-secrets -n engine \
  --from-literal=auth-token="$(openssl rand -hex 32)" \
  --from-literal=worker-secret="$(openssl rand -hex 32)" \
  --from-literal=database-url="postgres://engine:<password>@<postgres-host>:5432/engine" \
  --from-literal=tenant-key="$(openssl rand -hex 32)"

# 2. Install (external PostgreSQL via the secret above)
helm install engine ./charts/execution \
  --namespace engine --create-namespace

# Or with the bundled single-instance PostgreSQL:
helm install engine ./charts/execution \
  --namespace engine --create-namespace \
  --set postgres.enabled=true \
  --set postgres.password="<strong-password>" \
  --set secrets.existingSecret=engine-secrets
```

With external PostgreSQL, leave `postgres.enabled=false` and put the connection
string in the secret key named by `secrets.databaseUrlKey`. With
`postgres.enabled=true`, the chart creates a StatefulSet and derives
`DATABASE_URL` from its own Secret; `postgres.existingSecret` can supply that
Secret instead of `postgres.password`.

## Upgrade / rollback

```bash
helm upgrade engine ./charts/execution --namespace engine
helm rollback engine --namespace engine        # previous revision
```

State carries `schema_version` and is normalized on read, but this release has
no `ALTER`-based table migration. Roll forward after a schema bump rather than
back past it. Back up before upgrading; see
[backup and restore](../../docs/operations/backup-restore.md).

## Multi-replica

Set `replicaCount > 1` **only** with PostgreSQL (SQLite serialises writers).
PostgreSQL row locks and `SKIP LOCKED` prevent duplicate leases; the
multi-replica test runs against a live PostgreSQL instance and is skipped in a
default `cargo test`. A live multi-replica deployment is not covered by this
chart's local checks. `/metrics` counters and the request rate limit are
per replica, so scrape every pod and size the limit accordingly. Workers are
separate from this chart and scale independently.

## Values

See `values.yaml` for the full reference. Commonly changed keys:

| Key | Default | Meaning |
|---|---|---|
| `replicaCount` | `1` | Engine pods; keep at 1 with SQLite. |
| `image.repository`, `image.tag` | `ghcr.io/kasitek-labs/execution`, chart `appVersion` | Server image. |
| `engine.addr` | `0.0.0.0:8080` | Listen address; match the Service port. |
| `engine.tenantId` | `default` | Required `x-tenant-id`. |
| `engine.rateLimitPerMinute` | `600` | Per-replica authorization rate limit; `0` disables. |
| `secrets.existingSecret` | `engine-secrets` | Secret holding the keys below. |
| `postgres.enabled` | `false` | Create a bundled PostgreSQL 16 instead of using `database-url`. |
| `persistence.enabled` | `false` | SQLite PVC at `/data`; single replica only. |

Secret keys referenced by the chart: `auth-token` and `worker-secret`
(optional; omitting a key disables that check), `database-url` (needed for
external PostgreSQL; without it and without `persistence.enabled`, the pod
uses an ephemeral SQLite file in its working directory), `tenant-key`,
`tenant-keys`, and `tenant-active-key-id`. Credentials are never inlined except
the dev-only generated PostgreSQL password.

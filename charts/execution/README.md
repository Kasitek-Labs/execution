# KasiTek Execution Helm chart

One release per tenant (hard-separated model: own engine, own database,
own keys). See `docs/operations/deployment-blueprint.md` in the repository
for the full deployment shape.

## Install

```bash
# 1. Create secrets out-of-band (never commit these values)
kubectl create secret generic engine-secrets \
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

## Upgrade / rollback

```bash
helm upgrade engine ./charts/execution --namespace engine
helm rollback engine --namespace engine        # previous revision
```

## Multi-replica

Set `replicaCount > 1` **only** with PostgreSQL (SQLite serializes
writers). The server holds no process-wide lock, so replicas are stateless
per request; scale workers the same way.

## Values

See `values.yaml` for the full reference. Secrets are always referenced
from an existing Secret (`secrets.existingSecret`) — the chart never
inlines credentials except the dev-only generated PostgreSQL password.

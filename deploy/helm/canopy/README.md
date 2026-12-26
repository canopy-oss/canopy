# Canopy Helm Chart

Deploys Canopy in a high-availability Kubernetes topology with external PostgreSQL, Redis, and S3-compatible bucket storage:

- **Migration hook Job** (`canopy-server migrate`): single-shot `pre-install,pre-upgrade` Helm hook that runs SeaORM migrations, registers first-party OAuth clients, syncs default plugin bundles into PostgreSQL + object storage, and ensures configured static tenants and default root plugins.
- **API Deployment** (`canopy-server serve`): stateless, horizontally scalable HTTP/WebSocket/MCP pods (`database.migrate_on_startup = false`, `worker.enabled = false`) with a per-pod bounded `emptyDir` uncompressed plugin cache.
- **Worker Deployment** (`canopy-server worker`): independently scalable background task queue and sweeper pods.

## Quick start

```bash
kubectl create secret generic canopy-secrets \
  --from-literal=CANOPY_SERVER_DATABASE__URL="postgres://user:pass@postgres:5432/canopy" \
  --from-literal=CANOPY_SERVER_EVENT_BUS__URL="redis://redis:6379/0" \
  --from-literal=AWS_ACCESS_KEY_ID="..." \
  --from-literal=AWS_SECRET_ACCESS_KEY="..."

helm install canopy deploy/helm/canopy \
  --set config.publicOrigin=https://canopy.example.com \
  --set config.objectStorage.url=s3://canopy-assets \
  --set secrets.existingSecret=canopy-secrets
```

## Scaling API and workers independently

```bash
helm upgrade canopy deploy/helm/canopy \
  --reuse-values \
  --set server.replicaCount=4 \
  --set worker.replicaCount=3
```

## Customizing default plugins

The `migrate` hook Job loads shipped `.tgz` plugin archives from `/usr/local/share/canopy/plugins` and layers drop-in `.tgz` archives from `/etc/canopy/plugins` on top (matching package names override shipped versions). Because `migrate` syncs default plugins into PostgreSQL and object storage, API pods do not need custom plugin volumes mounted.

### Option A: Derived Docker image

```dockerfile
FROM ghcr.io/canopy/canopy-server:latest
COPY ./my-plugins/*.tgz /etc/canopy/plugins/
```

Point `image.repository` and `image.tag` at your derived image.

### Option B: Runtime volume or initContainer mount

Mount a PVC/ConfigMap or fetch `.tgz` bundles into the `migrate` Job via `customPlugins`:

```yaml
customPlugins:
  initContainer:
    name: fetch-plugins
    image: amazon/aws-cli:2
    command: ["aws", "s3", "sync", "s3://my-company-plugins/", "/etc/canopy/plugins/"]
```

To replace shipped defaults completely, set `config.defaultPlugins.includeShipped: false`.
To change the initial root plugin package used for newly created tenants, set `config.defaultPlugins.root` to an installed default plugin package name (or override per tenant via `config.tenants[].rootPlugin`).

## Deploying with Helmfile

An example [`helmfile.yaml.gotmpl`](../helmfile.yaml.gotmpl) is included alongside the chart:

```bash
export CANOPY_PUBLIC_ORIGIN="https://canopy.example.com"
export CANOPY_BUCKET_URL="s3://canopy-assets"
export CANOPY_EXISTING_SECRET="canopy-secrets"

helmfile -f deploy/helm/helmfile.yaml.gotmpl diff
helmfile -f deploy/helm/helmfile.yaml.gotmpl apply
```

#!/usr/bin/env bash
set -euo pipefail

# Layer 2 Kubernetes deployment end-to-end test using an ephemeral `kind` cluster.
#
# Exercises the full production HA Helm chart topology:
#   - In-cluster PostgreSQL, Redis, and S3-compatible object storage (SeaweedFS)
#   - `pre-install` Helm hook Job (`canopy-server migrate` + shipped plugin sync to Postgres & S3)
#   - Stateless API Deployment (`canopy-server serve`, 2 replicas, readOnlyRootFilesystem)
#   - Standalone background worker Deployment (`canopy-server worker`, 2 replicas)
#   - Chart-native `helm test` connection hook
#   - Live HTTP, OAuth metadata, static tenant, `canopy-server tenant setup`, DB, S3, and Redis checks
#   - In-place `helm upgrade --wait --atomic` verifying `pre-upgrade` idempotency and config rollout
#
# Usage:
#   scripts/test-k8s-e2e.sh [--image canopy-server:k8s-e2e] [--skip-build] [--cluster canopy-k8s-e2e] [--keep-cluster]

cd "$(dirname "${BASH_SOURCE[0]}")/.."

image="${CANOPY_K8S_IMAGE:-canopy-server:k8s-e2e}"
skip_build="false"
cluster_name="${CANOPY_K8S_CLUSTER_NAME:-canopy-k8s-e2e}"
keep_cluster="${CANOPY_K8S_KEEP_CLUSTER:-false}"
namespace="canopy-e2e"
release="canopy"
local_port="18080"
seaweedfs_image="${CANOPY_K8S_SEAWEEDFS_IMAGE:-chrislusf/seaweedfs:4.08}"

while [[ $# -gt 0 ]]; do
    case "$1" in
        --image)
            image="$2"
            shift 2
            ;;
        --skip-build)
            skip_build="true"
            shift
            ;;
        --cluster)
            cluster_name="$2"
            shift 2
            ;;
        --keep-cluster)
            keep_cluster="true"
            shift
            ;;
        *)
            echo "Unknown argument: $1" >&2
            exit 1
            ;;
    esac
done

require_cmd() {
    if ! command -v "$1" >/dev/null 2>&1; then
        echo "Missing required command: $1" >&2
        exit 1
    fi
}

require_cmd docker
require_cmd kind
require_cmd kubectl
require_cmd helm
require_cmd curl

docker_mem_bytes="$(docker info --format '{{.MemTotal}}' 2>/dev/null || echo 0)"
if [[ "${docker_mem_bytes}" =~ ^[0-9]+$ ]] && (( docker_mem_bytes > 0 && docker_mem_bytes < 3221225472 )); then
    docker_mem_gib="$(awk -v b="${docker_mem_bytes}" 'BEGIN { printf "%.1f", b / 1073741824 }')"
    echo "Warning: Docker daemon only has ${docker_mem_gib} GiB RAM; building canopy-server and running a kind HA cluster typically needs at least 4 GiB (e.g. colima start --cpu 4 --memory 6)." >&2
fi

if [[ "${image}" != *:* ]]; then
    echo "--image must include a tag (e.g. canopy-server:k8s-e2e), got: ${image}" >&2
    exit 1
fi

image_repo="${image%:*}"
image_tag="${image##*:}"

tmp_dir="$(mktemp -d "${TMPDIR:-/tmp}/canopy-k8s-e2e.XXXXXX")"
kubeconfig_file="${tmp_dir}/kubeconfig"
port_forward_pid=""
cluster_created="false"

stop_port_forward() {
    if [[ -n "${port_forward_pid}" ]]; then
        kill "${port_forward_pid}" >/dev/null 2>&1 || true
        wait "${port_forward_pid}" >/dev/null 2>&1 || true
        port_forward_pid=""
    fi
}

dump_diagnostics() {
    if [[ "${cluster_created}" != "true" ]] || [[ ! -f "${kubeconfig_file}" ]]; then
        return
    fi

    echo "================ KUBERNETES E2E FAILURE DIAGNOSTICS ================" >&2
    kubectl --kubeconfig "${kubeconfig_file}" -n "${namespace}" get all,jobs,secrets,configmaps -o wide >&2 || true
    echo "--- Recent Events ---" >&2
    kubectl --kubeconfig "${kubeconfig_file}" -n "${namespace}" get events --sort-by='.lastTimestamp' >&2 || true
    echo "--- Pod Descriptions ---" >&2
    kubectl --kubeconfig "${kubeconfig_file}" -n "${namespace}" describe pods >&2 || true

    for selector in \
        "app.kubernetes.io/component=migration" \
        "app.kubernetes.io/component=server" \
        "app.kubernetes.io/component=worker" \
        "app=s3"; do
        echo "--- Logs (${selector}) ---" >&2
        kubectl --kubeconfig "${kubeconfig_file}" -n "${namespace}" logs -l "${selector}" --all-containers --tail=200 >&2 || true
    done
    echo "====================================================================" >&2
}

cleanup() {
    local exit_code=$?
    stop_port_forward

    if (( exit_code != 0 )); then
        dump_diagnostics
    fi

    if [[ "${cluster_created}" == "true" ]] && [[ "${keep_cluster}" != "true" ]]; then
        echo "==> Deleting kind cluster ${cluster_name}"
        kind delete cluster --name "${cluster_name}" >/dev/null 2>&1 || true
    elif [[ "${cluster_created}" == "true" ]]; then
        echo "==> Keeping kind cluster ${cluster_name} (export KUBECONFIG via: kind get kubeconfig --name ${cluster_name})"
    fi

    rm -rf -- "${tmp_dir}"
}

trap cleanup EXIT

kctl() {
    kubectl --kubeconfig "${kubeconfig_file}" -n "${namespace}" "$@"
}

if [[ "${skip_build}" != "true" ]]; then
    echo "==> Building ${image} from Dockerfile"
    docker build -t "${image}" .
else
    echo "==> Using prebuilt image ${image}"
    docker image inspect "${image}" >/dev/null
fi

if kind get clusters 2>/dev/null | grep -Fxq "${cluster_name}"; then
    echo "==> Removing stale kind cluster ${cluster_name}"
    kind delete cluster --name "${cluster_name}"
fi

echo "==> Creating ephemeral kind cluster ${cluster_name}"
kind create cluster --name "${cluster_name}" --kubeconfig "${kubeconfig_file}" --wait 120s
cluster_created="true"

echo "==> Loading ${image} into kind cluster"
kind load docker-image "${image}" --name "${cluster_name}"

echo "==> Creating namespace ${namespace} and backing services (PostgreSQL, Redis, SeaweedFS S3)"
kubectl --kubeconfig "${kubeconfig_file}" create namespace "${namespace}"

cat <<EOF | kctl apply -f -
apiVersion: v1
kind: Secret
metadata:
  name: canopy-e2e-secrets
type: Opaque
stringData:
  CANOPY_SERVER_DATABASE__URL: "postgres://canopy:canopy@postgres:5432/canopy"
  CANOPY_SERVER_EVENT_BUS__URL: "redis://redis:6379/0"
  AWS_ACCESS_KEY_ID: "canopy"
  AWS_SECRET_ACCESS_KEY: "canopysecret"
---
apiVersion: apps/v1
kind: Deployment
metadata:
  name: postgres
spec:
  replicas: 1
  selector:
    matchLabels:
      app: postgres
  template:
    metadata:
      labels:
        app: postgres
    spec:
      containers:
        - name: postgres
          image: postgres:17-alpine
          env:
            - name: POSTGRES_USER
              value: canopy
            - name: POSTGRES_PASSWORD
              value: canopy
            - name: POSTGRES_DB
              value: canopy
          ports:
            - containerPort: 5432
          readinessProbe:
            exec:
              command: ["pg_isready", "-U", "canopy", "-d", "canopy"]
            initialDelaySeconds: 2
            periodSeconds: 2
---
apiVersion: v1
kind: Service
metadata:
  name: postgres
spec:
  selector:
    app: postgres
  ports:
    - port: 5432
      targetPort: 5432
---
apiVersion: apps/v1
kind: Deployment
metadata:
  name: redis
spec:
  replicas: 1
  selector:
    matchLabels:
      app: redis
  template:
    metadata:
      labels:
        app: redis
    spec:
      containers:
        - name: redis
          image: redis:7-alpine
          ports:
            - containerPort: 6379
          readinessProbe:
            exec:
              command: ["redis-cli", "ping"]
            initialDelaySeconds: 2
            periodSeconds: 2
---
apiVersion: v1
kind: Service
metadata:
  name: redis
spec:
  selector:
    app: redis
  ports:
    - port: 6379
      targetPort: 6379
---
apiVersion: v1
kind: ConfigMap
metadata:
  name: s3-config
data:
  s3.json: |
    {
      "identities": [
        {
          "name": "canopy",
          "credentials": [
            {
              "accessKey": "canopy",
              "secretKey": "canopysecret"
            }
          ],
          "actions": ["Admin", "Read", "List", "Tagging", "Write"]
        }
      ]
    }
---
apiVersion: apps/v1
kind: Deployment
metadata:
  name: s3
spec:
  replicas: 1
  selector:
    matchLabels:
      app: s3
  template:
    metadata:
      labels:
        app: s3
    spec:
      containers:
        - name: seaweedfs
          image: ${seaweedfs_image}
          args:
            - server
            - -dir=/data
            - -ip=127.0.0.1
            - -ip.bind=0.0.0.0
            - -master.volumeSizeLimitMB=64
            - -s3
            - -s3.port=8333
            - -s3.config=/etc/seaweedfs/s3.json
          ports:
            - name: s3
              containerPort: 8333
            - name: filer
              containerPort: 8888
            - name: master
              containerPort: 9333
          readinessProbe:
            tcpSocket:
              port: 8333
            initialDelaySeconds: 3
            periodSeconds: 2
          volumeMounts:
            - name: s3-config
              mountPath: /etc/seaweedfs
              readOnly: true
            - name: data
              mountPath: /data
      volumes:
        - name: s3-config
          configMap:
            name: s3-config
        - name: data
          emptyDir: {}
---
apiVersion: v1
kind: Service
metadata:
  name: s3
spec:
  selector:
    app: s3
  ports:
    - name: s3
      port: 8333
      targetPort: 8333
EOF

echo "==> Waiting for PostgreSQL, Redis, and SeaweedFS S3 to become ready"
kctl rollout status deployment/postgres --timeout=180s
kctl rollout status deployment/redis --timeout=180s
kctl rollout status deployment/s3 --timeout=180s

echo "==> Creating S3 bucket canopy-assets in SeaweedFS"
for attempt in $(seq 1 30); do
    if kctl exec deployment/s3 -- sh -ec 'echo "s3.bucket.create -name canopy-assets" | weed shell -master=127.0.0.1:9333' >/dev/null 2>&1; then
        break
    fi
    if (( attempt == 30 )); then
        echo "Failed to create SeaweedFS S3 bucket canopy-assets" >&2
        exit 1
    fi
    sleep 1
done

cat > "${tmp_dir}/values-e2e.yaml" <<EOF
image:
  repository: ${image_repo}
  tag: ${image_tag}
  pullPolicy: Never

server:
  replicaCount: 2
  resources:
    requests:
      cpu: 100m
      memory: 128Mi
    limits:
      memory: 512Mi

worker:
  enabled: true
  replicaCount: 2
  resources:
    requests:
      cpu: 100m
      memory: 128Mi
    limits:
      memory: 512Mi

migration:
  enabled: true
  resources:
    requests:
      cpu: 100m
      memory: 128Mi
    limits:
      memory: 512Mi

config:
  publicOrigin: "http://localhost:${local_port}"
  allowInsecureLoopback: true
  objectStorage:
    backend: bucket
    url: "s3://canopy-assets"
    prefix: "e2e"
    options:
      region: "us-east-1"
      endpoint: "http://s3:8333"
      allow_http: "true"
      virtual_hosted_style_request: "false"
  eventBus:
    backend: redis
  tenants:
    - slug: e2e
      auth:
        type: passkey

secrets:
  existingSecret: canopy-e2e-secrets
EOF

echo "==> Installing Canopy Helm chart (HA: 2 API pods + 2 worker pods + pre-install migrate Job)"
KUBECONFIG="${kubeconfig_file}" helm upgrade --install "${release}" deploy/helm/canopy \
    --namespace "${namespace}" \
    -f "${tmp_dir}/values-e2e.yaml" \
    --wait \
    --atomic \
    --timeout 5m

echo "==> Running Helm chart connection test"
KUBECONFIG="${kubeconfig_file}" helm test "${release}" --namespace "${namespace}" --logs

assert_deployment_healthy() {
    local deploy_name="$1"
    local component="$2"
    local expected="$3"

    kctl rollout status "deployment/${deploy_name}" --timeout=120s

    local ready updated available
    ready="$(kctl get "deployment/${deploy_name}" -o jsonpath='{.status.readyReplicas}')"
    updated="$(kctl get "deployment/${deploy_name}" -o jsonpath='{.status.updatedReplicas}')"
    available="$(kctl get "deployment/${deploy_name}" -o jsonpath='{.status.availableReplicas}')"

    if [[ "${ready}" != "${expected}" ]] || [[ "${updated}" != "${expected}" ]] || [[ "${available}" != "${expected}" ]]; then
        echo "Expected ${expected}/${expected}/${expected} (ready/updated/available) for deployment/${deploy_name}, found ${ready}/${updated}/${available}" >&2
        exit 1
    fi

    local restarts
    restarts="$(kctl get pods -l "app.kubernetes.io/instance=${release},app.kubernetes.io/component=${component}" \
        -o jsonpath='{range .items[*]}{range .status.containerStatuses[*]}{.restartCount}{"\n"}{end}{end}' | awk '{s+=$1} END {print s+0}')"

    if (( restarts != 0 )); then
        echo "Expected 0 restarts for ${component} pods, found ${restarts}" >&2
        exit 1
    fi
}

echo "==> Verifying Deployment readiness and zero restarts"
assert_deployment_healthy "${release}" server 2
assert_deployment_healthy "${release}-worker" worker 2

echo "==> Verifying PostgreSQL state created by pre-install migrate Job"
tenant_count="$(kctl exec deployment/postgres -- psql -U canopy -d canopy -tAc "SELECT count(*) FROM tenants WHERE slug = 'e2e';")"
if [[ "${tenant_count}" != "1" ]]; then
    echo "Expected static tenant 'e2e' in Postgres, found count=${tenant_count}" >&2
    exit 1
fi

root_plugin_count="$(kctl exec deployment/postgres -- psql -U canopy -d canopy -tAc "SELECT count(*) FROM tenant_root_plugins trp JOIN tenants t ON t.id = trp.tenant_id WHERE t.slug = 'e2e';")"
if [[ "${root_plugin_count}" != "1" ]]; then
    echo "Expected initialized root plugin for tenant 'e2e', found count=${root_plugin_count}" >&2
    exit 1
fi

default_plugins="$(kctl exec deployment/postgres -- psql -U canopy -d canopy -tAc "SELECT name FROM default_plugins ORDER BY name;")"
echo "Synced default plugins:"
echo "${default_plugins}"
for expected_plugin in \
    "@canopy/plugin-chat" \
    "@canopy/plugin-document" \
    "@canopy/plugin-todo" \
    "@canopy/plugin-workspace"; do
    if ! grep -Fxq "${expected_plugin}" <<< "${default_plugins}"; then
        echo "Missing synced default plugin in Postgres: ${expected_plugin}" >&2
        exit 1
    fi
done

oauth_client_count="$(kctl exec deployment/postgres -- psql -U canopy -d canopy -tAc "SELECT count(*) FROM oauth_clients;")"
if (( oauth_client_count < 1 )); then
    echo "Expected registered OAuth clients in Postgres, found count=${oauth_client_count}" >&2
    exit 1
fi

echo "==> Verifying plugin archives were uploaded to S3 bucket under e2e/ prefix"
s3_listing="$(kctl exec deployment/s3 -- sh -ec 'echo "fs.ls /buckets/canopy-assets/e2e/plugins" | weed shell -master=127.0.0.1:9333')"
echo "${s3_listing}"
if ! grep -Eq '^[> ]*[a-f0-9]{16,}' <<< "${s3_listing}"; then
    echo "Expected synced plugin blob objects under /buckets/canopy-assets/e2e/plugins in SeaweedFS" >&2
    exit 1
fi

echo "==> Verifying Redis connections from Canopy API & worker pods"
redis_clients="$(kctl exec deployment/redis -- redis-cli CLIENT LIST | wc -l | tr -d ' ')"
echo "Active Redis clients: ${redis_clients}"
if (( redis_clients < 2 )); then
    echo "Expected active Redis clients from Canopy pods, found ${redis_clients}" >&2
    exit 1
fi

echo "==> Verifying in-cluster operator command (canopy-server tenant setup e2e)"
setup_output="$(kctl exec "deployment/${release}" -- canopy-server tenant setup e2e)"
echo "${setup_output}"
setup_url="$(grep -Eo "http://localhost:${local_port}/[^[:space:]]+" <<< "${setup_output}" | head -n 1)"
if [[ -z "${setup_url}" ]]; then
    echo "Failed to parse setup URL from canopy-server tenant setup output" >&2
    exit 1
fi

start_port_forward() {
    stop_port_forward
    kctl port-forward "svc/${release}" "${local_port}:80" >"${tmp_dir}/port-forward.log" 2>&1 &
    port_forward_pid=$!

    for _ in $(seq 1 60); do
        if curl -fsS "http://localhost:${local_port}/api/health" >/dev/null 2>&1; then
            return 0
        fi
        sleep 0.25
    done

    echo "Timed out waiting for port-forward to svc/${release}" >&2
    cat "${tmp_dir}/port-forward.log" >&2 || true
    return 1
}

verify_http_endpoints() {
    start_port_forward

    local health
    health="$(curl -fsS "http://localhost:${local_port}/api/health")"
    echo "GET /api/health -> ${health}"
    grep -Fq '"status":"ok"' <<< "${health}"

    curl -fsS "http://localhost:${local_port}/" | grep -Fq "Canopy"
    curl -fsS "http://localhost:${local_port}/t/e2e/" | grep -Fq "Canopy"

    local oauth_meta
    oauth_meta="$(curl -fsS "http://localhost:${local_port}/.well-known/oauth-authorization-server")"
    echo "GET /.well-known/oauth-authorization-server -> ${oauth_meta}"
    grep -Fq "\"issuer\":\"http://localhost:${local_port}\"" <<< "${oauth_meta}"
}

echo "==> Running live HTTP/Web/OAuth/Passkey checks against Kubernetes Service"
verify_http_endpoints
curl -fsS "${setup_url}" | grep -Eiq "passkey|canopy"
stop_port_forward

echo "==> Testing in-place Helm upgrade (pre-upgrade migrate idempotency + config checksum rollout)"
before_checksum="$(kctl get "deployment/${release}" -o jsonpath='{.spec.template.metadata.annotations.checksum/config}')"

KUBECONFIG="${kubeconfig_file}" helm upgrade "${release}" deploy/helm/canopy \
    --namespace "${namespace}" \
    -f "${tmp_dir}/values-e2e.yaml" \
    --set config.workerQueue.concurrency=8 \
    --wait \
    --atomic \
    --timeout 5m

after_checksum="$(kctl get "deployment/${release}" -o jsonpath='{.spec.template.metadata.annotations.checksum/config}')"
if [[ "${before_checksum}" == "${after_checksum}" ]]; then
    echo "Expected checksum/config annotation to change after config upgrade" >&2
    exit 1
fi

assert_deployment_healthy "${release}" server 2
assert_deployment_healthy "${release}-worker" worker 2

echo "==> Re-running Helm test and HTTP checks after upgrade"
KUBECONFIG="${kubeconfig_file}" helm test "${release}" --namespace "${namespace}" --logs
verify_http_endpoints
stop_port_forward

echo "Layer 2 Kubernetes E2E passed!"

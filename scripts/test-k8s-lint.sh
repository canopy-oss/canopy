#!/usr/bin/env bash
set -euo pipefail

# Layer 1 Kubernetes deployment validation:
#   - `helm lint --strict`
#   - `helm template` + `kubeconform` schema validation across HA configuration matrices
#   - Manifest invariant checks (security contexts, Helm hooks, rendered canopy.toml)
#   - Negative validation tests for `canopy.validateHa`
#   - `helmfile template` + `kubeconform` validation across default & prod environments
#
# Usage:
#   scripts/test-k8s-lint.sh [--kube-version 1.31.0] [--require-helmfile]

cd "$(dirname "${BASH_SOURCE[0]}")/.."

chart_dir="deploy/helm/canopy"
helmfile_path="deploy/helm/helmfile.yaml.gotmpl"
kube_version="${CANOPY_K8S_SCHEMA_VERSION:-1.31.0}"
schema_cache_dir="${CANOPY_KUBECONFORM_CACHE_DIR:-}"
require_helmfile="false"

while [[ $# -gt 0 ]]; do
    case "$1" in
        --kube-version)
            kube_version="$2"
            shift 2
            ;;
        --schema-cache)
            schema_cache_dir="$2"
            shift 2
            ;;
        --require-helmfile)
            require_helmfile="true"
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

require_cmd helm
require_cmd kubeconform

tmp_dir="$(mktemp -d "${TMPDIR:-/tmp}/canopy-k8s-lint.XXXXXX")"
trap 'rm -rf -- "$tmp_dir"' EXIT

validate_schema() {
    local label="$1"
    local manifest="$2"
    local cache_args=()

    if [[ -n "${schema_cache_dir}" ]]; then
        mkdir -p "${schema_cache_dir}"
        cache_args=(-cache "${schema_cache_dir}")
    fi

    echo "==> Schema-validating ${label} (Kubernetes ${kube_version})"
    kubeconform -strict -summary -kubernetes-version "${kube_version}" ${cache_args[@]+"${cache_args[@]}"} "${manifest}"
}

assert_contains() {
    local file="$1"
    local pattern="$2"
    local message="$3"

    if ! grep -Eq "${pattern}" "${file}"; then
        echo "Assertion failed (${message}): expected pattern '${pattern}' in ${file}" >&2
        exit 1
    fi
}

assert_template_fails() {
    local label="$1"
    local expected_error="$2"
    shift 2

    echo "==> Verifying invalid config fails: ${label}"
    local err_file="${tmp_dir}/neg.err"
    if helm template canopy "${chart_dir}" "$@" >"${tmp_dir}/neg.out" 2>"${err_file}"; then
        echo "Expected helm template to fail for '${label}', but it succeeded." >&2
        exit 1
    fi

    if ! grep -Fq "${expected_error}" "${err_file}"; then
        echo "Expected error containing '${expected_error}' for '${label}', got:" >&2
        cat "${err_file}" >&2
        exit 1
    fi
}

echo "==> Running helm lint --strict (inline secrets)"
helm lint "${chart_dir}" --strict \
    --set secrets.databaseUrl="postgres://canopy:secret@postgres:5432/canopy" \
    --set secrets.redisUrl="redis://redis:6379/0"

echo "==> Running helm lint --strict (existingSecret + ingress)"
helm lint "${chart_dir}" --strict \
    --set secrets.existingSecret="canopy-secrets" \
    --set ingress.enabled=true

# Matrix 1: Default HA deployment with inline database/redis credentials.
default_ha="${tmp_dir}/default-ha.yaml"
helm template canopy "${chart_dir}" \
    --namespace canopy \
    --set secrets.databaseUrl="postgres://canopy:secret@postgres:5432/canopy" \
    --set secrets.redisUrl="redis://redis:6379/0" \
    --set secrets.extraEnv.AWS_ACCESS_KEY_ID="test-key" \
    --set secrets.extraEnv.AWS_SECRET_ACCESS_KEY="test-secret" \
    > "${default_ha}"

validate_schema "default HA matrix" "${default_ha}"

echo "==> Verifying default HA manifest invariants"
assert_contains "${default_ha}" '"helm.sh/hook": pre-install,pre-upgrade' "migration pre-install/pre-upgrade hook"
assert_contains "${default_ha}" '"helm.sh/hook": test' "helm test connection hook"
assert_contains "${default_ha}" 'checksum/config:' "config checksum annotation for rolling updates"
assert_contains "${default_ha}" 'readOnlyRootFilesystem: true' "read-only root filesystem"
assert_contains "${default_ha}" 'runAsNonRoot: true' "non-root pod security context"
assert_contains "${default_ha}" 'migrate_on_startup = false' "API pods disable startup migrations"
assert_contains "${default_ha}" 'backend = "bucket"' "HA object storage backend"
assert_contains "${default_ha}" 'backend = "redis"' "HA event bus backend"
assert_contains "${default_ha}" 'enabled = false' "API pods disable embedded worker"
assert_contains "${default_ha}" 'app.kubernetes.io/component: worker' "standalone worker deployment"

# Matrix 2: existingSecret + Ingress + TLS + static tenants (passkey & OIDC).
cat > "${tmp_dir}/values-full.yaml" <<'EOF'
secrets:
  existingSecret: canopy-secrets
ingress:
  enabled: true
  className: nginx
  annotations:
    cert-manager.io/cluster-issuer: letsencrypt-prod
  hosts:
    - host: canopy.example.com
      paths:
        - path: /
          pathType: Prefix
  tls:
    - secretName: canopy-tls
      hosts:
        - canopy.example.com
config:
  publicOrigin: https://canopy.example.com
  tenants:
    - slug: personal
      auth:
        type: passkey
    - slug: acme
      rootPlugin: "@canopy/plugin-workspace"
      auth:
        type: oidc
        issuerUrl: "https://idp.example.com/realms/acme"
        clientId: "canopy-web"
        clientSecret: "replace-me"
        maxAgeSeconds: 3600
EOF

full_manifest="${tmp_dir}/full-matrix.yaml"
helm template canopy "${chart_dir}" \
    --namespace canopy \
    -f "${tmp_dir}/values-full.yaml" \
    > "${full_manifest}"

validate_schema "existingSecret + ingress + tenants matrix" "${full_manifest}"
assert_contains "${full_manifest}" 'kind: Ingress' "ingress rendered"
assert_contains "${full_manifest}" 'slug = "personal"' "passkey static tenant rendered"
assert_contains "${full_manifest}" 'slug = "acme"' "OIDC static tenant rendered"
assert_contains "${full_manifest}" 'max_age_seconds = 3600' "OIDC max_age_seconds rendered"

# Matrix 3: Custom plugins via initContainer + worker disabled.
cat > "${tmp_dir}/values-init-plugins.yaml" <<'EOF'
secrets:
  existingSecret: canopy-secrets
worker:
  enabled: false
customPlugins:
  initContainer:
    name: fetch-plugins
    image: amazon/aws-cli:2
    command: ["aws", "s3", "sync", "s3://company-plugins/", "/etc/canopy/plugins/"]
EOF

init_manifest="${tmp_dir}/init-plugins.yaml"
helm template canopy "${chart_dir}" \
    --namespace canopy \
    -f "${tmp_dir}/values-init-plugins.yaml" \
    > "${init_manifest}"

validate_schema "customPlugins.initContainer matrix" "${init_manifest}"
assert_contains "${init_manifest}" 'name: fetch-plugins' "custom plugin initContainer rendered"

# Matrix 4: Custom plugins via volumeSource.
cat > "${tmp_dir}/values-volume-plugins.yaml" <<'EOF'
secrets:
  existingSecret: canopy-secrets
customPlugins:
  volumeSource:
    persistentVolumeClaim:
      claimName: canopy-custom-plugins
EOF

volume_manifest="${tmp_dir}/volume-plugins.yaml"
helm template canopy "${chart_dir}" \
    --namespace canopy \
    -f "${tmp_dir}/values-volume-plugins.yaml" \
    > "${volume_manifest}"

validate_schema "customPlugins.volumeSource matrix" "${volume_manifest}"
assert_contains "${volume_manifest}" 'claimName: canopy-custom-plugins' "custom plugin PVC volumeSource rendered"

# Matrix 5: Migration disabled.
no_migrate_manifest="${tmp_dir}/no-migrate.yaml"
helm template canopy "${chart_dir}" \
    --namespace canopy \
    --set secrets.existingSecret="canopy-secrets" \
    --set migration.enabled=false \
    > "${no_migrate_manifest}"

validate_schema "migration disabled matrix" "${no_migrate_manifest}"

# Negative validation checks for canopy.validateHa.
assert_template_fails \
    "missing secrets" \
    "Set secrets.existingSecret or secrets.databaseUrl"

assert_template_fails \
    "missing redisUrl" \
    "Set secrets.existingSecret or secrets.redisUrl" \
    --set secrets.databaseUrl="postgres://canopy:secret@postgres:5432/canopy"

assert_template_fails \
    "non-redis event bus" \
    'HA Kubernetes deployments require config.eventBus.backend = "redis"' \
    --set secrets.existingSecret="canopy-secrets" \
    --set config.eventBus.backend="local"

assert_template_fails \
    "non-bucket object storage" \
    'HA Kubernetes deployments require config.objectStorage.backend = "bucket"' \
    --set secrets.existingSecret="canopy-secrets" \
    --set config.objectStorage.backend="disk"

assert_template_fails \
    "empty default root plugin" \
    "config.defaultPlugins.root must be a valid npm package name" \
    --set secrets.existingSecret="canopy-secrets" \
    --set config.defaultPlugins.root=""

# Helmfile validation (optional locally unless --require-helmfile is set; enforced in CI).
if command -v helmfile >/dev/null 2>&1; then
    for env_name in default prod; do
        hf_manifest="${tmp_dir}/helmfile-${env_name}.yaml"
        echo "==> Rendering helmfile (${env_name} environment)"
        CANOPY_PUBLIC_ORIGIN="https://canopy.example.com" \
        CANOPY_BUCKET_URL="s3://canopy-assets" \
        CANOPY_EXISTING_SECRET="canopy-secrets" \
        CANOPY_INGRESS_ENABLED="true" \
        CANOPY_INGRESS_CLASS="nginx" \
        CANOPY_INGRESS_HOST="canopy.example.com" \
            helmfile -f "${helmfile_path}" -e "${env_name}" template > "${hf_manifest}"
        validate_schema "helmfile (${env_name})" "${hf_manifest}"
    done
elif [[ "${require_helmfile}" == "true" ]]; then
    echo "Missing required command: helmfile" >&2
    exit 1
else
    echo "==> Skipping helmfile template check (helmfile not installed)"
fi

echo "Layer 1 Kubernetes lint & schema checks passed."

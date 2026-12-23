#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."

for tool in docker cargo python3; do
    command -v "$tool" >/dev/null || { echo "Missing prerequisite: $tool" >&2; exit 1; }
done
docker compose version >/dev/null

# Job control gives each command its own process group. Forward shutdown to the
# whole group, including Cargo's compiler and Dioxus subprocesses on macOS/Linux.
set -m
child_pid=''
server_pid=''
staging_dir=''
compose_started=false
compose=(docker compose -f compose.yaml -p canopy-dev)

cleanup() {
    local status=$?
    trap - EXIT
    trap '' INT TERM
    if [[ -n "$child_pid" ]]; then
        kill -TERM -- "-$child_pid" 2>/dev/null || true
        wait "$child_pid" 2>/dev/null || true
    fi
    if [[ -n "$server_pid" ]]; then
        kill -TERM -- "-$server_pid" 2>/dev/null || true
        wait "$server_pid" 2>/dev/null || true
    fi
    if [[ "$compose_started" == true ]]; then
        echo 'Stopping development dependencies...'
        "${compose[@]}" stop || status=1
    fi
    if [[ -n "$staging_dir" ]]; then
        rm -rf -- "$staging_dir"
    fi
    exit "$status"
}
trap cleanup EXIT
# Ctrl-C is the normal way to end an interactive dev session.
trap 'exit 0' INT
trap 'exit 143' TERM

run() {
    local status=0
    "$@" &
    child_pid=$!
    wait "$child_pid" || status=$?
    child_pid=''
    return "$status"
}

staging_dir=$(mktemp -d "${TMPDIR:-/tmp}/canopy-dev-build.XXXXXX")

# Public development images do not need credentials. A leftover Docker Desktop
# credential setting should not prevent a Colima-only machine from starting them.
docker_config_file="${DOCKER_CONFIG:-$HOME/.docker}/config.json"
credential_store=$(python3 - "$docker_config_file" <<'PY'
import json, pathlib, sys
path = pathlib.Path(sys.argv[1])
print(json.loads(path.read_text()).get("credsStore", "") if path.exists() else "")
PY
)
if [[ -n "$credential_store" ]] && ! command -v "docker-credential-$credential_store" >/dev/null; then
    dev_docker_host="${DOCKER_HOST:-$(docker context inspect --format '{{.Endpoints.docker.Host}}')}"
    mkdir -p "$staging_dir/docker"
    python3 - "$docker_config_file" "$staging_dir/docker/config.json" <<'PY'
import json, pathlib, sys
config = json.loads(pathlib.Path(sys.argv[1]).read_text())
public_config = {key: config[key] for key in ["cliPluginsExtraDirs"] if key in config}
pathlib.Path(sys.argv[2]).write_text(json.dumps(public_config))
PY
    export DOCKER_HOST="$dev_docker_host"
    export DOCKER_CONFIG="$staging_dir/docker"
    echo 'Using an isolated Docker config for public development images (credential helper is missing).'
fi

compose_started=true
run "${compose[@]}" up -d --wait --wait-timeout 180

echo 'Applying database schema and seeding the acme tenant...'
run cargo run --locked -p canopy-server-repositories-seaorm --example seed_dev
run cargo run -p canopy-cli -- plugin build \
    --manifest-path plugins/todo/canopy-plugin.toml --name canopy/todo --output "$staging_dir/todo.plugin"
run cargo run -p canopy-cli -- plugin push \
    "$staging_dir/todo.plugin" 127.0.0.1:5000/canopy/todo:1.0.0 --plain-http
run cargo run -p canopy-cli -- plugin build \
    --manifest-path plugins/workspace/canopy-plugin.toml --name canopy/workspace --output "$staging_dir/workspace.plugin"
run cargo run -p canopy-cli -- plugin push \
    "$staging_dir/workspace.plugin" 127.0.0.1:5000/canopy/workspace:1.0.0 --plain-http

run bash scripts/build-web.sh

export CANOPY_SERVER_ALLOW_INSECURE_LOOPBACK="${CANOPY_SERVER_ALLOW_INSECURE_LOOPBACK:-true}"
export CANOPY_SERVER_PUBLIC_ORIGIN="${CANOPY_SERVER_PUBLIC_ORIGIN:-http://localhost:3000}"
export CANOPY_SERVER_REGISTRIES="${CANOPY_SERVER_REGISTRIES:-http://127.0.0.1:5000,ghcr.io}"
export CANOPY_SERVER_AGENTS__ALLOW_STDIO="${CANOPY_SERVER_AGENTS__ALLOW_STDIO:-true}"
export CANOPY_NSH_WEB_DIR="${CANOPY_NSH_WEB_DIR:-target/nsh-web}"

echo 'Starting Canopy Server at http://localhost:3000/ (Ctrl-C to stop).'
echo 'Browser: open http://localhost:3000/ (tenant acme, user alice, password alice-dev-password).'
echo 'TUI / Desktop: `canopy auth login --server http://localhost:3000`, then `canopy tui` or `cargo run -p canopy-app-native`.'
cargo run -p canopy-server &
server_pid=$!

wait "$server_pid"

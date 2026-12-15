#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."

for tool in docker cargo rustup dx wasm-tools openssl python3; do
    command -v "$tool" >/dev/null || { echo "Missing prerequisite: $tool" >&2; exit 1; }
done
docker compose version >/dev/null
if ! rustup target list --installed | grep -qx 'wasm32-unknown-unknown'; then
    echo 'Install the browser target: rustup target add wasm32-unknown-unknown' >&2
    exit 1
fi

# Job control gives each command its own process group. Forward shutdown to the
# whole group, including Cargo's compiler and Dioxus subprocesses on macOS/Linux.
set -m
child_pid=''
server_pid=''
dev_dir=''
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
        "${compose[@]}" down --volumes || status=1
    fi
    if [[ -n "$dev_dir" ]]; then
        rm -rf -- "$dev_dir"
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

# Fresh layouts and cache allow repeated builds of the same development version.
dev_dir=$(mktemp -d "${TMPDIR:-/tmp}/canopy-dev.XXXXXX")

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
    mkdir -p "$dev_dir/docker"
    python3 - "$docker_config_file" "$dev_dir/docker/config.json" <<'PY'
import json, pathlib, sys
config = json.loads(pathlib.Path(sys.argv[1]).read_text())
public_config = {key: config[key] for key in ["cliPluginsExtraDirs"] if key in config}
pathlib.Path(sys.argv[2]).write_text(json.dumps(public_config))
PY
    export DOCKER_HOST="$dev_docker_host"
    export DOCKER_CONFIG="$dev_dir/docker"
    echo 'Using an isolated Docker config for public development images (credential helper is missing).'
fi

cat > "$dev_dir/canopy.toml" <<'CONFIG'
public_origin = "http://localhost:3000"
allow_insecure_loopback_auth = true
[[registries]]
host = "127.0.0.1:5000"
plain_http = true
[plugin_cache]
directory = "target/plugin-cache"
[session]
issuer = "http://localhost:3000"
audience = "canopy-web"
key_id = "canopy-dev-session"
lifetime_seconds = 3600
private_key_file = "session-private.pem"
public_key_file = "session-public.pem"
CONFIG

run openssl genpkey -algorithm ED25519 -out "$dev_dir/session-private.pem"
run openssl pkey -in "$dev_dir/session-private.pem" -pubout -out "$dev_dir/session-public.pem"

compose_started=true
run "${compose[@]}" up -d --wait --wait-timeout 180

export CANOPY_DATABASE_URL="${CANOPY_DATABASE_URL:-sqlite://$dev_dir/canopy.db}"

echo 'Applying database schema and seeding the acme tenant...'
run cargo run --locked -p canopy-server-repositories-seaorm --example seed_dev
run cargo run --locked -p canopy-cli -- plugin build \
    --manifest-path plugins/todo/Cargo.toml --name canopy/todo --output "$dev_dir/todo.plugin"
run cargo run --locked -p canopy-cli -- plugin push \
    "$dev_dir/todo.plugin" 127.0.0.1:5000/canopy/todo:1.0.0 --plain-http
run cargo run --locked -p canopy-cli -- plugin build \
    --manifest-path plugins/workspace/Cargo.toml --name canopy/workspace --output "$dev_dir/workspace.plugin"
run cargo run --locked -p canopy-cli -- plugin push \
    "$dev_dir/workspace.plugin" 127.0.0.1:5000/canopy/workspace:1.0.0 --plain-http

export CANOPY_CONFIG="$dev_dir/canopy.toml"
echo 'Starting Canopy Workspace at http://localhost:3000/ (Ctrl-C to stop).'
echo 'Sign in with tenant acme, Keycloak user alice, password alice-dev-password.'
CANOPY_LISTEN=127.0.0.1:3001 cargo run --locked -p canopy --no-default-features --features server --bin canopy &
server_pid=$!

# Suppress proxy logs containing OAuth callback query parameters.
export DIOXUS_LOG="${DIOXUS_LOG:-error,dx=info,dioxus_cli=info},dx::serve::proxy=off,dioxus_cli::serve::proxy=off"
dx serve --web --package canopy --bin canopy \
    --addr 127.0.0.1 --port 3000 --open false --interactive false "$@" &
child_pid=$!

# Stop both process groups when either server exits.
while kill -0 "$server_pid" 2>/dev/null && kill -0 "$child_pid" 2>/dev/null; do
    sleep 1
done

if ! kill -0 "$server_pid" 2>/dev/null; then
    wait "$server_pid"
else
    wait "$child_pid"
fi

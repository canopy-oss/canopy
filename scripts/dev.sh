#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."

for tool in docker cargo rustup dx wasm-tools surreal openssl python3; do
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
host = "localhost:5000"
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

echo 'Applying SurrealDB schemas and creating the acme tenant...'
bootstrap_sql() {
    local namespace="$1" database="$2" file="$3"
    # Keep Bash job notifications out of the SQL command's stderr log.
    run bash -c '
        exec surreal sql --endpoint http://127.0.0.1:8000 --namespace "$1" --database "$2" --hide-welcome --multi --json \
            < "$3" > "$4/schema-result.json" 2> "$4/schema-error.txt"
    ' _ "$namespace" "$database" "$file" "$dev_dir"
    if [[ -s "$dev_dir/schema-error.txt" ]]; then
        cat "$dev_dir/schema-error.txt" >&2
        return 1
    fi
    # The SQL shell can report per-statement errors while exiting successfully.
    python3 - "$dev_dir/schema-result.json" "$namespace/$database> " <<'PY'
import json, pathlib, sys
prompt = sys.argv[2]
lines = pathlib.Path(sys.argv[1]).read_text().splitlines()
# The CLI can prefix its JSON output with the namespace/database prompt.
text = "\n".join(line[len(prompt):] if line.startswith(prompt) else line for line in lines).strip()
decoder = json.JSONDecoder()
def check(value):
    if isinstance(value, list):
        for item in value:
            check(item)
    elif isinstance(value, str) or (isinstance(value, dict) and (value.get("status") == "ERR" or "error" in value or "Err" in value)):
        raise SystemExit(f"SurrealDB bootstrap failed: {value}")
while text:
    value, end = decoder.raw_decode(text)
    check(value)
    text = text[end:].strip()
PY
    echo "Applied $file"
}
bootstrap_sql sys_admin tenants canopy-server-repositories/src/surreal_db/init_tenants.surql
bootstrap_sql sys_admin tenants dev/tenant.surql
bootstrap_sql 00000000-0000-0000-0000-000000000001 app canopy-server-repositories/src/surreal_db/init.surql
bootstrap_sql 00000000-0000-0000-0000-000000000001 app dev/workspace.surql
run cargo run --locked -p canopy-cli -- plugin build \
    --manifest-path plugins/todo/Cargo.toml --name canopy/todo --output "$dev_dir/todo.plugin"
run cargo run --locked -p canopy-cli -- plugin push \
    "$dev_dir/todo.plugin" localhost:5000/canopy/todo:1.0.0 --plain-http
run cargo run --locked -p canopy-cli -- plugin build \
    --manifest-path plugins/workspace/Cargo.toml --name canopy/workspace --output "$dev_dir/workspace.plugin"
run cargo run --locked -p canopy-cli -- plugin push \
    "$dev_dir/workspace.plugin" localhost:5000/canopy/workspace:1.0.0 --plain-http

# Dioxus builds both targets and manages the native server and hot reload.
export CANOPY_CONFIG="$dev_dir/canopy.toml"
export CANOPY_SURREAL_URL=ws://127.0.0.1:8000
echo 'Starting Canopy Workspace at http://localhost:3000/ (Ctrl-C to stop).'
echo 'Sign in with tenant acme, Keycloak user alice, password alice-dev-password.'
run dx serve --web --fullstack true --package canopy --bin canopy \
    --addr 127.0.0.1 --port 3000 --open false --interactive false "$@"

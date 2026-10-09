#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."

for tool in docker cargo rustup dx; do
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
cat > "$dev_dir/canopy.toml" <<'CONFIG'
root_plugin = "localhost:5000/canopy/hello-world:0.1.0"
public_origin = "http://localhost:3000"
[[registries]]
host = "localhost:5000"
plain_http = true
[plugin_cache]
directory = "cache/plugins"
CONFIG

compose_started=true
run "${compose[@]}" up -d --wait --wait-timeout 60
run cargo run --locked -p canopy-cli -- plugin build \
    --manifest-path plugins/hello_world/Cargo.toml --output "$dev_dir/hello-world.oci"
run cargo run --locked -p canopy-cli -- plugin push \
    "$dev_dir/hello-world.oci" localhost:5000/canopy/hello-world:0.1.0 --plain-http

# Dioxus builds both targets and manages the native server and hot reload.
export CANOPY_CONFIG="$dev_dir/canopy.toml"
export CANOPY_SURREAL_URL=ws://127.0.0.1:8000
echo 'Starting Canopy at http://localhost:3000/ (Ctrl-C to stop).'
run dx serve --web --fullstack true --package canopy --bin canopy \
    --addr 127.0.0.1 --port 3000 --open false --interactive false "$@"

#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."

for tool in cargo python3 npm curl; do
    command -v "$tool" >/dev/null || { echo "Missing prerequisite: $tool" >&2; exit 1; }
done

# Job control gives each command its own process group. Forward shutdown to the
# whole group on macOS/Linux.
set -m
child_pid=''
server_pid=''
staging_dir=''
compose_file=''
compose_started=false
compose=()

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
        echo 'Stopping local compose services...'
        "${compose[@]}" stop >/dev/null 2>&1 || status=1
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

staging_dir=$(mktemp -d "${TMPDIR:-/tmp}/canopy-dev-build.XXXXXX")
mkdir -p "$staging_dir/logs"

# Start optional local Docker Compose services when dev/compose.local.yaml is present.
if [[ -f "dev/compose.local.yaml" ]]; then
    command -v docker >/dev/null || { echo "Missing prerequisite for dev/compose.local.yaml: docker" >&2; exit 1; }
    docker compose version >/dev/null
    compose_file="dev/compose.local.yaml"
    compose=(docker compose -f "$compose_file" -p canopy-dev)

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
    fi
fi

# Resolve optional custom dev config.
dev_config_source=""
if [[ -n "${CANOPY_SERVER_CONFIG:-}" ]]; then
    if [[ ! -f "$CANOPY_SERVER_CONFIG" ]]; then
        echo "Configured CANOPY_SERVER_CONFIG not found: $CANOPY_SERVER_CONFIG" >&2
        exit 1
    fi
    dev_config_source="$CANOPY_SERVER_CONFIG"
elif [[ -f "dev/canopy.local.toml" ]]; then
    dev_config_source="$PWD/dev/canopy.local.toml"
fi

# Runs a batch of "Label::shell command" tasks in parallel with a live spinner,
# hiding stdout/stderr unless a task fails (in which case its full log is dumped).
run_parallel() {
    local status=0
    python3 - "$staging_dir/logs" "$@" <<'PY' &
import os, signal, subprocess, sys, time

log_dir = sys.argv[1]
specs = []
for idx, raw in enumerate(sys.argv[2:]):
    label, cmd = raw.split("::", 1)
    log_path = os.path.join(log_dir, f"step-{os.getpid()}-{idx}.log")
    specs.append({"label": label, "cmd": cmd, "log": log_path})

procs = []
try:
    for spec in specs:
        log_file = open(spec["log"], "wb")
        proc = subprocess.Popen(
            ["bash", "-euo", "pipefail", "-c", spec["cmd"]],
            stdout=log_file,
            stderr=subprocess.STDOUT,
            start_new_session=True,
        )
        procs.append({
            **spec,
            "proc": proc,
            "file": log_file,
            "start": time.monotonic(),
            "end": None,
            "rc": None,
        })

    is_tty = sys.stdout.isatty()
    frames = "⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏"
    tick = 0
    drawn = 0
    printed_done = set()

    def render(final=False):
        global drawn
        if is_tty:
            if drawn > 0:
                sys.stdout.write(f"\x1b[{drawn}A")
            for item in procs:
                elapsed = (item["end"] or time.monotonic()) - item["start"]
                if item["rc"] is None:
                    icon = f"\x1b[36m{frames[tick % len(frames)]}\x1b[0m"
                    suffix = f"\x1b[2m{elapsed:.1f}s\x1b[0m"
                elif item["rc"] == 0:
                    icon = "\x1b[32m✓\x1b[0m"
                    suffix = f"\x1b[2m{elapsed:.1f}s\x1b[0m"
                else:
                    icon = "\x1b[31m✗\x1b[0m"
                    suffix = f"\x1b[31mfailed ({elapsed:.1f}s)\x1b[0m"
                sys.stdout.write(f"\x1b[2K  {icon} {item['label']}  {suffix}\n")
            sys.stdout.flush()
            drawn = len(procs)
        else:
            for idx, item in enumerate(procs):
                if item["rc"] is not None and idx not in printed_done:
                    printed_done.add(idx)
                    elapsed = item["end"] - item["start"]
                    mark = "✓" if item["rc"] == 0 else "✗"
                    print(f"  {mark} {item['label']} ({elapsed:.1f}s)", flush=True)

    while True:
        alive = False
        for item in procs:
            if item["rc"] is None:
                rc = item["proc"].poll()
                if rc is None:
                    alive = True
                else:
                    item["rc"] = rc
                    item["end"] = time.monotonic()
                    item["file"].close()
        render()
        if not alive:
            break
        tick += 1
        time.sleep(0.1)

    render(final=True)

    failed = [item for item in procs if item["rc"] != 0]
    if failed:
        for item in failed:
            print(f"\n\x1b[1;31m━━ {item['label']} failed (exit {item['rc']}) ━━\x1b[0m", file=sys.stderr)
            with open(item["log"], "r", errors="replace") as f:
                sys.stderr.write(f.read())
        sys.exit(1)
except KeyboardInterrupt:
    for item in procs:
        if item["rc"] is None:
            try:
                os.killpg(item["proc"].pid, signal.SIGTERM)
            except ProcessLookupError:
                pass
    sys.exit(130)
finally:
    for item in procs:
        if not item["file"].closed:
            item["file"].close()
PY
    child_pid=$!
    wait "$child_pid" || status=$?
    child_pid=''
    return "$status"
}

# Build merged effective dev config: always includes loopback dev defaults and the
# local `default` passkey tenant, plus any tenants/overrides from dev/canopy.local.toml.
effective_config_path="$staging_dir/canopy.toml"
config_summary_path="$staging_dir/config-summary.json"
default_origin="${CANOPY_SERVER_PUBLIC_ORIGIN:-http://localhost:3000}"

python3 - "$dev_config_source" "$effective_config_path" "$config_summary_path" "$default_origin" <<'PY'
import json, pathlib, re, sys
try:
    import tomllib
except ImportError:
    tomllib = None

src_raw = sys.argv[1]
dst_path = pathlib.Path(sys.argv[2])
summary_path = pathlib.Path(sys.argv[3])
default_origin = sys.argv[4]

raw = pathlib.Path(src_raw).read_text() if src_raw else ""
parsed = tomllib.loads(raw) if (tomllib and raw.strip()) else {}

has_allow_loopback = (
    "allow_insecure_loopback" in parsed
    if tomllib
    else bool(re.search(r"(?m)^\s*allow_insecure_loopback\s*=", raw))
)
has_public_origin = (
    "public_origin" in parsed
    if tomllib
    else bool(re.search(r"(?m)^\s*public_origin\s*=", raw))
)
has_agents_table = (
    "agents" in parsed
    if tomllib
    else bool(re.search(r"(?m)^\s*\[agents\]\s*$", raw))
)
raw_tenants = parsed.get("tenants", []) if tomllib else []
has_default_tenant = (
    any(
        isinstance(t, dict) and str(t.get("slug", "")).strip().lower() == "default"
        for t in raw_tenants
    )
    if tomllib
    else bool(re.search(r'(?mi)^\s*slug\s*=\s*"default"\s*$', raw))
)

prefix = []
if not has_allow_loopback:
    prefix.append("allow_insecure_loopback = true")
if not has_public_origin:
    prefix.append(f'public_origin = "{default_origin}"')

parts = []
if prefix:
    parts.append("\n".join(prefix))
if raw.strip():
    parts.append(raw.rstrip())

suffix = []
if not has_agents_table:
    suffix.append("[agents]\nallow_stdio = true")
if not has_default_tenant:
    suffix.append('[[tenants]]\nslug = "default"\n\n[tenants.auth]\ntype = "passkey"')
if suffix:
    parts.append("\n\n".join(suffix))

merged = "\n\n".join(parts) + "\n"
dst_path.write_text(merged)

final_parsed = tomllib.loads(merged) if tomllib else {}
origin = str(final_parsed.get("public_origin", default_origin)).rstrip("/")
tenants = []
for entry in final_parsed.get("tenants", []):
    if isinstance(entry, dict) and "slug" in entry:
        slug = str(entry["slug"]).strip().lower()
        auth = entry.get("auth") or {}
        auth_type = str(auth.get("type", "unknown")) if isinstance(auth, dict) else "unknown"
        tenants.append({"slug": slug, "auth": auth_type})

if not tenants:
    tenants = [{"slug": "default", "auth": "passkey"}]

summary_path.write_text(json.dumps({"origin": origin, "tenants": tenants}))
PY

server_origin=$(python3 -c 'import json, sys; print(json.load(open(sys.argv[1]))["origin"])' "$config_summary_path")

echo ""
echo "Preparing Canopy dev environment..."

# Phase 1: start optional local compose services while compiling host Rust binaries.
if [[ -n "$compose_file" ]]; then
    compose_started=true
    run_parallel \
        "Docker services (${compose_file})::docker compose -f '${compose_file}' -p canopy-dev up -d --wait --wait-timeout 180" \
        "Rust binaries (server, cli)::cargo build -p canopy-server --bin canopy-server -p canopy-cli --bin canopy"
else
    run_parallel \
        "Rust binaries (server, cli)::cargo build -p canopy-server --bin canopy-server -p canopy-cli --bin canopy"
fi

# Phase 2: build and pack first-party plugins into a temporary default-plugins directory.
dev_plugins_dir="$staging_dir/plugins"
mkdir -p "$dev_plugins_dir"

run_parallel \
    "Plugin bundle: @canopy/plugin-workspace::./target/debug/canopy plugin build --manifest-path plugins/workspace && npm pack --ignore-scripts --silent --pack-destination '$dev_plugins_dir' '$PWD/plugins/workspace' >/dev/null" \
    "Plugin bundle: @canopy/plugin-chat::./target/debug/canopy plugin build --manifest-path plugins/chat && npm pack --ignore-scripts --silent --pack-destination '$dev_plugins_dir' '$PWD/plugins/chat' >/dev/null" \
    "Plugin bundle: @canopy/plugin-todo::./target/debug/canopy plugin build --manifest-path plugins/todo && npm pack --ignore-scripts --silent --pack-destination '$dev_plugins_dir' '$PWD/plugins/todo' >/dev/null" \
    "Plugin bundle: @canopy/plugin-document::./target/debug/canopy plugin build --manifest-path plugins/document && npm pack --ignore-scripts --silent --pack-destination '$dev_plugins_dir' '$PWD/plugins/document' >/dev/null"

export CANOPY_SERVER_CONFIG="$effective_config_path"
export CANOPY_SERVER_DEFAULT_PLUGINS__INCLUDE_SHIPPED=false
export CANOPY_SERVER_DEFAULT_PLUGINS__DIRECTORY="$dev_plugins_dir"
export CANOPY_SERVER_LOG_FORMAT="${CANOPY_SERVER_LOG_FORMAT:-pretty}"
export RUST_LOG="${RUST_LOG:-info,sqlx=warn}"

./target/debug/canopy-server &
server_pid=$!

for _ in $(seq 1 100); do
    if curl -fsS "${server_origin}/api/health" >/dev/null 2>&1; then
        break
    fi
    if ! kill -0 "$server_pid" 2>/dev/null; then
        echo "canopy-server exited unexpectedly before becoming healthy" >&2
        exit 1
    fi
    sleep 0.1
done

curl -fsS "${server_origin}/api/health" >/dev/null

python3 - "$config_summary_path" "$dev_config_source" "$compose_file" <<'PY'
import json, pathlib, re, sys

summary = json.loads(pathlib.Path(sys.argv[1]).read_text())
origin = summary["origin"].rstrip("/")
tenants = summary["tenants"]
config_source = sys.argv[2]
compose_file = sys.argv[3]
mcp_url = f"{origin}/mcp"

tenant_labels = ", ".join(f"{t['slug']} ({t['auth']})" for t in tenants)
has_passkey = any(t["auth"] == "passkey" for t in tenants)

lines = [
    ("SECTION", "SERVICES", ""),
    ("KV", "Web App / API", f"{origin}/"),
    ("KV", "Tenants", tenant_labels),
    ("KV", "MCP Endpoint", f"{mcp_url}  (Streamable HTTP + OAuth 2.1)"),
    ("KV", "Plugins", "@canopy/plugin-{workspace,chat,todo,document}"),
]

if config_source:
    rel = config_source.replace(str(pathlib.Path.cwd()) + "/", "")
    lines.append(("KV", "Dev Config", f"{rel}  (+ default passkey tenant)"))
else:
    lines.append(("NOTE", "Add custom tenants (e.g. OIDC SSO) via dev/canopy.local.toml (see dev/canopy.example.toml)", ""))

if compose_file:
    lines.append(("KV", "Local Compose", compose_file))

if has_passkey:
    lines.extend([
        ("BLANK", "", ""),
        ("SECTION", "PASSKEY AUTH  (tenant: default)", ""),
        ("KV", "Enroll Device", "./target/debug/canopy-server tenant setup default --open"),
    ])

lines.extend([
    ("BLANK", "", ""),
    ("SECTION", "CONNECT MCP", ""),
    ("KV", "Claude Code", f"claude mcp add --transport http canopy {mcp_url}"),
    ("KV", "Codex CLI", f"codex mcp add canopy --url {mcp_url}"),
    ("KV", "Antigravity", f"agy mcp add canopy {mcp_url}"),
    ("BLANK", "", ""),
    ("SECTION", "CLI / NATIVE APP", ""),
    ("KV", "Login", f"canopy auth login --server {origin}"),
    ("KV", "Agents", "canopy agent create --help"),
    ("KV", "TUI / Desktop", "canopy tui   |   cargo run -p canopy-app-native"),
])

rendered = []
for kind, left, right in lines:
    if kind == "SECTION":
        rendered.append(f"  \033[1;36m{left}\033[0m")
    elif kind == "KV":
        rendered.append(f"    \033[1m{left:<18}\033[0m {right}")
    elif kind == "NOTE":
        rendered.append(f"    \033[2m{left}\033[0m")
    else:
        rendered.append("")

ansi_re = re.compile(r"\x1b\[[0-9;]*m")
def vis_len(s: str) -> int:
    return len(ansi_re.sub("", s))

title = " Canopy Dev Environment Ready (Ctrl-C to stop) "
width = max(len(title) + 4, *(vis_len(r) + 2 for r in rendered))

top = f"\033[36m╭─\033[1m{title}\033[0;36m{'─' * (width - len(title) - 1)}╮\033[0m"
bot = f"\033[36m╰{'─' * width}╯\033[0m"

print()
print(top)
print(f"\033[36m│\033[0m{' ' * width}\033[36m│\033[0m")
for r in rendered:
    pad = width - vis_len(r)
    print(f"\033[36m│\033[0m{r}{' ' * pad}\033[36m│\033[0m")
print(f"\033[36m│\033[0m{' ' * width}\033[36m│\033[0m")
print(bot)
print()
PY

wait "$server_pid"

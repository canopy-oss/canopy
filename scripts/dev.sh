#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."

for tool in docker cargo python3; do
    command -v "$tool" >/dev/null || { echo "Missing prerequisite: $tool" >&2; exit 1; }
done
docker compose version >/dev/null

# Job control gives each command its own process group. Forward shutdown to the
# whole group on macOS/Linux.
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

# Auto-detect a local ACP stdio runner for the default software-dev agents unless disabled or overridden.
dev_agents_disabled=false
case "${CANOPY_DEV_STDIO_AGENTS:-}" in
    0|false|FALSE|off|OFF|none|NONE) dev_agents_disabled=true ;;
esac

dev_agents_source=""
if [[ "$dev_agents_disabled" == false ]]; then
    if [[ -n "${CANOPY_DEV_AGENTS_FILE:-}" ]]; then
        dev_agents_source="file:${CANOPY_DEV_AGENTS_FILE}"
    elif [[ -f "dev/agents.local.json" ]]; then
        dev_agents_source="file:dev/agents.local.json"
    elif [[ -n "${CANOPY_DEV_AGENT_COMMAND:-}" ]]; then
        dev_agents_source="preset:${CANOPY_DEV_AGENT_COMMAND} ${CANOPY_DEV_AGENT_ARGS:-}"
    elif command -v agy >/dev/null 2>&1; then
        export CANOPY_DEV_AGENT_COMMAND="agy"
        export CANOPY_DEV_AGENT_ARGS="acp --dangerously-skip-permissions"
        dev_agents_source="preset:agy acp --dangerously-skip-permissions"
    elif command -v claude-code-acp >/dev/null 2>&1; then
        export CANOPY_DEV_AGENT_COMMAND="claude-code-acp"
        export CANOPY_DEV_AGENT_ARGS=""
        dev_agents_source="preset:claude-code-acp"
    elif command -v codex-acp >/dev/null 2>&1; then
        export CANOPY_DEV_AGENT_COMMAND="codex-acp"
        export CANOPY_DEV_AGENT_ARGS=""
        dev_agents_source="preset:codex-acp"
    elif command -v claude >/dev/null 2>&1 && command -v npx >/dev/null 2>&1; then
        export CANOPY_DEV_AGENT_COMMAND="npx"
        export CANOPY_DEV_AGENT_ARGS="-y @zed-industries/claude-code-acp"
        dev_agents_source="preset:npx -y @zed-industries/claude-code-acp"
    elif command -v codex >/dev/null 2>&1 && command -v npx >/dev/null 2>&1; then
        export CANOPY_DEV_AGENT_COMMAND="npx"
        export CANOPY_DEV_AGENT_ARGS="-y @zed-industries/codex-acp"
        dev_agents_source="preset:npx -y @zed-industries/codex-acp"
    fi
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

compose_started=true

echo ""
echo "Preparing Canopy dev environment..."

# Phase 1: start Docker services while compiling all host Rust binaries in one cargo invocation.
run_parallel \
    "Docker services (keycloak, registry)::docker compose -f compose.yaml -p canopy-dev up -d --wait --wait-timeout 180" \
    "Rust binaries (server, cli, seed_dev)::cargo build -p canopy-server --bin canopy-server -p canopy-cli --bin canopy -p canopy-server-repositories-seaorm --example seed_dev"

# Phase 2: seed DB and build + push all plugins concurrently.
run_parallel \
    "Seed dev database (users + agents)::./target/debug/examples/seed_dev" \
    "Plugin: canopy/todo::./target/debug/canopy plugin build --manifest-path plugins/todo/canopy-plugin.toml --name canopy/todo --output '$staging_dir/todo.plugin' && ./target/debug/canopy plugin push '$staging_dir/todo.plugin' 127.0.0.1:5000/canopy/todo:1.0.0 --plain-http" \
    "Plugin: canopy/chat::./target/debug/canopy plugin build --manifest-path plugins/chat/canopy-plugin.toml --name canopy/chat --output '$staging_dir/chat.plugin' && ./target/debug/canopy plugin push '$staging_dir/chat.plugin' 127.0.0.1:5000/canopy/chat:1.0.0 --plain-http" \
    "Plugin: canopy/document::./target/debug/canopy plugin build --manifest-path plugins/document/canopy-plugin.toml --name canopy/document --output '$staging_dir/document.plugin' && ./target/debug/canopy plugin push '$staging_dir/document.plugin' 127.0.0.1:5000/canopy/document:1.0.0 --plain-http" \
    "Plugin: canopy/workspace::./target/debug/canopy plugin build --manifest-path plugins/workspace/canopy-plugin.toml --name canopy/workspace --output '$staging_dir/workspace.plugin' && ./target/debug/canopy plugin push '$staging_dir/workspace.plugin' 127.0.0.1:5000/canopy/workspace:1.0.0 --plain-http"

export CANOPY_SERVER_ALLOW_INSECURE_LOOPBACK="${CANOPY_SERVER_ALLOW_INSECURE_LOOPBACK:-true}"
export CANOPY_SERVER_PUBLIC_ORIGIN="${CANOPY_SERVER_PUBLIC_ORIGIN:-http://localhost:3000}"
export CANOPY_SERVER_REGISTRIES="${CANOPY_SERVER_REGISTRIES:-http://127.0.0.1:5000,ghcr.io}"
export CANOPY_SERVER_AGENTS__ALLOW_STDIO="${CANOPY_SERVER_AGENTS__ALLOW_STDIO:-true}"
export CANOPY_SERVER_PLUGIN_CACHE__DIRECTORY="${CANOPY_SERVER_PLUGIN_CACHE__DIRECTORY:-$staging_dir/plugin-cache}"

python3 - "$CANOPY_SERVER_PUBLIC_ORIGIN" "$dev_agents_source" <<'PY'
import json, pathlib, re, sys

origin = sys.argv[1].rstrip("/")
agents_source = sys.argv[2]
mcp_url = f"{origin}/mcp"

agents = []
if agents_source.startswith("file:"):
    path = pathlib.Path(agents_source[len("file:"):])
    if path.exists():
        for item in json.loads(path.read_text()):
            cmd = " ".join([item.get("command", ""), *item.get("args", [])]).strip()
            agents.append((item.get("display_name", "Agent"), cmd))
elif agents_source.startswith("preset:"):
    cmd = agents_source[len("preset:"):].strip()
    agents = [
        ("Staff Architect", cmd),
        ("Code Reviewer", cmd),
        ("QA Engineer", cmd),
    ]

lines = [
    ("SECTION", "SERVICES", ""),
    ("KV", "Web App / API", f"{origin}/  (tenants: acme, beta)"),
    ("KV", "MCP Endpoint", f"{mcp_url}  (Streamable HTTP + OAuth 2.1)"),
    ("KV", "Keycloak", "http://localhost:8080/  (realm: canopy-dev)"),
    ("KV", "OCI Registry", "http://127.0.0.1:5000/  (workspace, chat, todo, document)"),
    ("BLANK", "", ""),
    ("SECTION", "SEEDED USERS  (tenant: acme / beta)", ""),
    ("KV", "alice   (Owner)", "alice-dev-password    · Alice Developer"),
    ("KV", "bob     (Admin)", "bob-dev-password      · Bob Builder"),
    ("KV", "charlie (Member)", "charlie-dev-password  · Charlie Designer"),
    ("KV", "diana   (Member)", "diana-dev-password    · Diana QA"),
    ("BLANK", "", ""),
    ("SECTION", "SEEDED STDIO AGENTS  (mention with @ in Chat)", ""),
]

if agents:
    for name, cmd in agents:
        lines.append(("KV", f"@{name}", cmd))
    lines.append(("NOTE", "Customize via dev/agents.local.json (see dev/agents.example.json) or disable with CANOPY_DEV_STDIO_AGENTS=0", ""))
else:
    lines.append(("NOTE", "None seeded. Copy dev/agents.example.json -> dev/agents.local.json or install agy/claude/codex.", ""))

lines.extend([
    ("BLANK", "", ""),
    ("SECTION", "CONNECT MCP", ""),
    ("KV", "Claude Code", f"claude mcp add --transport http canopy {mcp_url}"),
    ("KV", "Codex CLI", f"codex mcp add canopy --url {mcp_url}"),
    ("KV", "Antigravity", f"agy mcp add canopy {mcp_url}"),
    ("BLANK", "", ""),
    ("SECTION", "CLI / NATIVE APP", ""),
    ("KV", "Login", f"canopy auth login --server {origin}"),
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

./target/debug/canopy-server &
server_pid=$!

wait "$server_pid"

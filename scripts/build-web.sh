#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."

out_dir="target/nsh-web"
mkdir -p "$out_dir"

if [[ "$(uname -s)" == "Darwin" ]] && [[ -z "${AR_wasm32_unknown_unknown:-}" ]]; then
    sysroot="$(rustc --print sysroot)"
    host_triple="$(rustc -vV | awk '/^host:/ { print $2 }')"
    llvm_ar="$sysroot/lib/rustlib/$host_triple/bin/llvm-ar"
    if [[ -x "$llvm_ar" ]]; then
        export AR_wasm32_unknown_unknown="$llvm_ar"
    fi
fi

echo "Building canopy-app-web/runtime (wasm32-unknown-unknown)..."
cargo build \
    --manifest-path canopy-app-web/runtime/Cargo.toml \
    --target wasm32-unknown-unknown \
    --config 'target.wasm32-unknown-unknown.rustflags=["-C", "link-arg=-zstack-size=8388608", "--cfg", "getrandom_backend=\"custom\""]' \
    --release

cp canopy-app-web/runtime/target/wasm32-unknown-unknown/release/canopy_app_web_runtime.wasm \
    "$out_dir/nsh.wasm"

nsh_web_dir="$(
    cargo metadata --manifest-path canopy-app-web/runtime/Cargo.toml --format-version 1 \
        | python3 -c '
import json, pathlib, sys
meta = json.load(sys.stdin)
for pkg in meta["packages"]:
    if pkg["name"] == "nsh-platform-web":
        print(pathlib.Path(pkg["manifest_path"]).parent / "web")
        sys.exit(0)
sys.exit("nsh-platform-web not found in cargo metadata")
'
)"
cp -R "$nsh_web_dir/." "$out_dir/"

echo "Building canopy-app-web/bridge (wasm32-unknown-unknown + wasm-bindgen)..."
cargo build \
    -p canopy-app-web-bridge \
    --target wasm32-unknown-unknown \
    --release

wasm-bindgen \
    --target web \
    --out-dir "$out_dir" \
    target/wasm32-unknown-unknown/release/canopy_app_web_bridge.wasm

echo "Emitting static index.html and shell.js..."
cp canopy-app-web/index.html "$out_dir/index.html"
cargo run --quiet -p canopy-host-nsh --example emit_shell_js > "$out_dir/shell.js"

echo "Web assets ready in $out_dir"

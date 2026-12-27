#!/usr/bin/env bash
set -euo pipefail

# Manages and validates Canopy's unified release version across Cargo, npm, and Helm.
#
# Usage:
#   scripts/version.sh current
#   scripts/version.sh check [--tag vX.Y.Z]
#   scripts/version.sh bump <X.Y.Z[-prerelease]>

cd "$(dirname "${BASH_SOURCE[0]}")/.."

cmd="${1:-}"
shift || true

case "$cmd" in
    current)
        python3 - <<'PY'
import pathlib, re, sys

text = pathlib.Path("Cargo.toml").read_text(encoding="utf-8")
match = re.search(r'(?ms)^\[workspace\.package\]\s.*?^version\s*=\s*"([^"]+)"', text)
if not match:
    sys.exit("error: could not find [workspace.package] version in Cargo.toml")
print(match.group(1))
PY
        ;;

    check)
        tag=""
        while [[ $# -gt 0 ]]; do
            case "$1" in
                --tag)
                    tag="${2:-}"
                    shift 2
                    ;;
                *)
                    echo "Unknown argument: $1" >&2
                    exit 1
                    ;;
            esac
        done

        python3 - "$tag" <<'PY'
import json
import pathlib
import re
import sys
import tomllib

SEMVER_RE = re.compile(
    r"^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)"
    r"(?:-([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?"
    r"(?:\+([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?$"
)

EXPECTED_SDK_NAME = "@canopy-oss/plugin-sdk"
EXPECTED_REPO_URL = "git+https://github.com/canopy-oss/canopy.git"

errors = []
tag = sys.argv[1]

root_cargo = tomllib.loads(pathlib.Path("Cargo.toml").read_text(encoding="utf-8"))
workspace = root_cargo.get("workspace", {})
ws_pkg = workspace.get("package", {})
ws_version = ws_pkg.get("version")

if not isinstance(ws_version, str) or not SEMVER_RE.match(ws_version):
    errors.append(f"Cargo.toml: [workspace.package].version must be valid semver, got {ws_version!r}")

members = workspace.get("members", [])
if not members:
    errors.append("Cargo.toml: [workspace].members is empty")

for member in members:
    member_toml = pathlib.Path(member) / "Cargo.toml"
    data = tomllib.loads(member_toml.read_text(encoding="utf-8"))
    pkg = data.get("package", {})
    ver = pkg.get("version")
    if ver != {"workspace": True}:
        errors.append(f"{member_toml}: expected `version.workspace = true`, got {ver!r}")
    if pkg.get("publish") is not False:
        errors.append(f"{member_toml}: internal workspace crate must set `publish = false`")

runtime_toml_path = pathlib.Path("canopy-app-web/runtime/Cargo.toml")
runtime_cargo = tomllib.loads(runtime_toml_path.read_text(encoding="utf-8"))
runtime_pkg = runtime_cargo.get("package", {})
runtime_version = runtime_pkg.get("version")
if runtime_pkg.get("publish") is not False:
    errors.append(f"{runtime_toml_path}: must set `publish = false`")

sdk_pkg_path = pathlib.Path("canopy-plugin/package.json")
sdk_pkg = json.loads(sdk_pkg_path.read_text(encoding="utf-8"))
sdk_version = sdk_pkg.get("version")
if sdk_pkg.get("name") != EXPECTED_SDK_NAME:
    errors.append(f"{sdk_pkg_path}: expected name {EXPECTED_SDK_NAME!r}, got {sdk_pkg.get('name')!r}")
if sdk_pkg.get("publishConfig", {}).get("access") != "public":
    errors.append(f"{sdk_pkg_path}: publishConfig.access must be 'public'")
if sdk_pkg.get("repository", {}).get("url") != EXPECTED_REPO_URL:
    errors.append(
        f"{sdk_pkg_path}: repository.url must be {EXPECTED_REPO_URL!r} for npm Trusted Publishing provenance"
    )
if "prepack" in sdk_pkg.get("scripts", {}):
    errors.append(f"{sdk_pkg_path}: scripts.prepack must not invoke Cargo during npm publish")

chart_path = pathlib.Path("deploy/helm/canopy/Chart.yaml")
chart_text = chart_path.read_text(encoding="utf-8")
chart_ver_match = re.search(r'(?m)^version:\s*["\']?([^"\'\s]+)["\']?\s*$', chart_text)
chart_app_match = re.search(r'(?m)^appVersion:\s*["\']?([^"\'\s]+)["\']?\s*$', chart_text)
chart_version = chart_ver_match.group(1) if chart_ver_match else None
chart_app_version = chart_app_match.group(1) if chart_app_match else None

tracked = {
    "Cargo.toml ([workspace.package].version)": ws_version,
    "canopy-app-web/runtime/Cargo.toml ([package].version)": runtime_version,
    "canopy-plugin/package.json (version)": sdk_version,
    "deploy/helm/canopy/Chart.yaml (version)": chart_version,
    "deploy/helm/canopy/Chart.yaml (appVersion)": chart_app_version,
}

for label, ver in tracked.items():
    if ver != ws_version:
        errors.append(f"version mismatch: {label} is {ver!r}, expected {ws_version!r}")

if tag:
    if not tag.startswith("v"):
        errors.append(f"release tag must start with 'v', got {tag!r}")
    else:
        tag_version = tag[1:]
        if not SEMVER_RE.match(tag_version):
            errors.append(f"release tag {tag!r} is not valid semver")
        elif tag_version != ws_version:
            errors.append(
                f"release tag {tag!r} (version {tag_version!r}) does not match repo version {ws_version!r}; "
                f"run `just bump-version {tag_version}` before tagging"
            )

if errors:
    print("Version alignment check failed:", file=sys.stderr)
    for err in errors:
        print(f"  - {err}", file=sys.stderr)
    sys.exit(1)

suffix = f" (matches tag {tag})" if tag else ""
print(f"Version alignment OK: {ws_version}{suffix}")
PY
        ;;

    bump)
        raw_version="${1:-}"
        if [[ -z "$raw_version" ]]; then
            echo "Usage: $0 bump <X.Y.Z[-prerelease]>" >&2
            exit 1
        fi

        version="${raw_version#v}"

        python3 - "$version" <<'PY'
import json
import pathlib
import re
import sys

SEMVER_RE = re.compile(
    r"^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)"
    r"(?:-([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?"
    r"(?:\+([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?$"
)

version = sys.argv[1]
if not SEMVER_RE.match(version):
    sys.exit(f"error: invalid semantic version {version!r} (expected e.g. 0.2.0 or 0.2.0-rc.1)")

def replace_once(path: pathlib.Path, pattern: str, repl: str) -> None:
    text = path.read_text(encoding="utf-8")
    updated, count = re.subn(pattern, repl, text, count=1, flags=re.MULTILINE | re.DOTALL)
    if count != 1:
        sys.exit(f"error: failed to update version in {path}")
    path.write_text(updated, encoding="utf-8")

# 1. Root Cargo.toml ([workspace.package].version)
replace_once(
    pathlib.Path("Cargo.toml"),
    r'(\[workspace\.package\]\s.*?^version\s*=\s*")[^"]+(")',
    rf'\g<1>{version}\g<2>',
)

# 2. Standalone WASM runtime crate
replace_once(
    pathlib.Path("canopy-app-web/runtime/Cargo.toml"),
    r'(\[package\]\s.*?^version\s*=\s*")[^"]+(")',
    rf'\g<1>{version}\g<2>',
)

# 3. TypeScript Plugin SDK package.json
sdk_path = pathlib.Path("canopy-plugin/package.json")
sdk_data = json.loads(sdk_path.read_text(encoding="utf-8"))
sdk_data["version"] = version
sdk_path.write_text(json.dumps(sdk_data, indent=2) + "\n", encoding="utf-8")

# 4. Helm Chart.yaml (version and appVersion)
chart_path = pathlib.Path("deploy/helm/canopy/Chart.yaml")
chart_text = chart_path.read_text(encoding="utf-8")
chart_text, c1 = re.subn(r'(?m)^version:\s*.*$', f"version: {version}", chart_text, count=1)
chart_text, c2 = re.subn(r'(?m)^appVersion:\s*.*$', f'appVersion: "{version}"', chart_text, count=1)
if c1 != 1 or c2 != 1:
    sys.exit(f"error: failed to update version/appVersion in {chart_path}")
chart_path.write_text(chart_text, encoding="utf-8")
PY

        echo "Updating Cargo.lock files..."
        cargo update --workspace --offline >/dev/null
        cargo update --workspace --offline --manifest-path canopy-app-web/runtime/Cargo.toml >/dev/null

        bash scripts/version.sh check

        cat <<EOF

Bumped Canopy release version to ${version}.
Next steps:
  git diff
  git commit -am "chore: release v${version}"
  git tag v${version}
  git push origin main v${version}
EOF
        ;;

    *)
        echo "Usage: $0 {current|check [--tag vX.Y.Z]|bump <version>}" >&2
        exit 1
        ;;
esac

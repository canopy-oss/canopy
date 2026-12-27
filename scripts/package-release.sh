#!/usr/bin/env bash
set -euo pipefail

# Packages two self-contained release tarballs for Homebrew and direct download:
#   - canopy-<version>-<os>-<arch>.tar.gz        (bin/canopy)
#   - canopy-server-<version>-<os>-<arch>.tar.gz (bin/canopy-server + share/canopy/plugins/*.tgz)
#
# Optional macOS code signing & notarization environment variables:
#   APPLE_SIGNING_IDENTITY  Developer ID Application identity (e.g. "Developer ID Application: Name (TEAMID)")
#   APPLE_NOTARY_PROFILE    keychain profile name configured via `xcrun notarytool store-credentials`
#
# Usage:
#   scripts/package-release.sh [--version 0.1.0] [--profile release|debug] [--out-dir dist/release]

cd "$(dirname "${BASH_SOURCE[0]}")/.."

version="${CANOPY_VERSION:-0.1.0}"
profile="release"
out_dir="dist/release"
entitlements="deploy/macos/entitlements.plist"

while [[ $# -gt 0 ]]; do
    case "$1" in
        --version)
            version="$2"
            shift 2
            ;;
        --profile)
            profile="$2"
            shift 2
            ;;
        --out-dir)
            out_dir="$2"
            shift 2
            ;;
        *)
            echo "Unknown argument: $1" >&2
            exit 1
            ;;
    esac
done

case "$profile" in
    release) cargo_flags=(--release) ;;
    debug) cargo_flags=() ;;
    *) echo "Invalid --profile: $profile (expected release or debug)" >&2; exit 1 ;;
esac

arch="$(uname -m)"
os="$(uname -s | tr '[:upper:]' '[:lower:]')"
case "$arch" in
    arm64|aarch64) arch="arm64" ;;
    x86_64|amd64) arch="x86_64" ;;
esac

stage_dir="$(mktemp -d "${TMPDIR:-/tmp}/canopy-pkg.XXXXXX")"
trap 'rm -rf -- "$stage_dir"' EXIT

echo "Building canopy-server and canopy (${profile})..."
cargo build --locked ${cargo_flags[@]+"${cargo_flags[@]}"} \
    -p canopy-server --bin canopy-server \
    -p canopy-cli --bin canopy

target_bin_dir="target/${profile}"
mkdir -p "${out_dir}"

sha256_file() {
    if command -v shasum >/dev/null 2>&1; then
        shasum -a 256 "$1" | awk '{print $1}'
    else
        sha256sum "$1" | awk '{print $1}'
    fi
}

sign_macos_binary() {
    local bin_path="$1"
    local identifier="$2"

    [[ "$os" == "darwin" ]] || return 0

    if [[ -n "${APPLE_SIGNING_IDENTITY:-}" ]]; then
        echo "Signing ${identifier} with Developer ID (${APPLE_SIGNING_IDENTITY})..."
        codesign --force --options runtime --timestamp \
            --identifier "${identifier}" \
            --entitlements "${entitlements}" \
            --sign "${APPLE_SIGNING_IDENTITY}" \
            "${bin_path}"
        codesign --verify --strict "${bin_path}"

        if [[ -n "${APPLE_NOTARY_PROFILE:-}" ]]; then
            local zip_path="${stage_dir}/${identifier}.zip"
            ditto -c -k --keepParent "${bin_path}" "${zip_path}"
            echo "Submitting ${identifier} for Apple notarization..."
            xcrun notarytool submit "${zip_path}" \
                --keychain-profile "${APPLE_NOTARY_PROFILE}" \
                --wait
            rm -f "${zip_path}"
        fi
    else
        codesign --force --identifier "${identifier}" --entitlements "${entitlements}" --sign - "${bin_path}"
    fi
}

# 1. Package CLI (`canopy`).
cli_name="canopy-${version}-${os}-${arch}"
cli_root="${stage_dir}/${cli_name}"
mkdir -p "${cli_root}/bin"
cp "${target_bin_dir}/canopy" "${cli_root}/bin/canopy"
sign_macos_binary "${cli_root}/bin/canopy" "io.github.canopy-oss.cli"

cli_tarball="${out_dir}/${cli_name}.tar.gz"
tar -C "${stage_dir}" -czf "${cli_tarball}" "${cli_name}"
cli_sha="$(sha256_file "${cli_tarball}")"
printf '%s  %s\n' "${cli_sha}" "$(basename "${cli_tarball}")" > "${cli_tarball}.sha256"

# 2. Package Server (`canopy-server` + shipped first-party plugins).
server_name="canopy-server-${version}-${os}-${arch}"
server_root="${stage_dir}/${server_name}"
mkdir -p "${server_root}/bin" "${server_root}/share/canopy/plugins"
cp "${target_bin_dir}/canopy-server" "${server_root}/bin/canopy-server"
sign_macos_binary "${server_root}/bin/canopy-server" "io.github.canopy-oss.server"

echo "Building and packing first-party default plugins..."
for plugin in workspace chat todo document; do
    "${target_bin_dir}/canopy" plugin build --manifest-path "plugins/${plugin}"
    npm pack --ignore-scripts --silent \
        --pack-destination "${server_root}/share/canopy/plugins" \
        "${PWD}/plugins/${plugin}" >/dev/null
done

server_tarball="${out_dir}/${server_name}.tar.gz"
tar -C "${stage_dir}" -czf "${server_tarball}" "${server_name}"
server_sha="$(sha256_file "${server_tarball}")"
printf '%s  %s\n' "${server_sha}" "$(basename "${server_tarball}")" > "${server_tarball}.sha256"

echo "CLI tarball:    ${cli_tarball} (${cli_sha})"
echo "Server tarball: ${server_tarball} (${server_sha})"

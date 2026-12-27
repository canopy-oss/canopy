#!/usr/bin/env bash
set -euo pipefail

# Builds and packages the native macOS Canopy.app bundle and drag-to-Applications .dmg.
#
# Optional signing & notarization environment variables:
#   APPLE_SIGNING_IDENTITY  Developer ID Application identity (falls back to ad-hoc `-` locally)
#   APPLE_NOTARY_PROFILE    keychain profile name from `xcrun notarytool store-credentials`
#   APPLE_NOTARY_KEYCHAIN   optional keychain path containing APPLE_NOTARY_PROFILE
#
# Usage:
#   scripts/package-macos-app.sh [--version 0.1.0] [--profile release|debug] [--universal] [--out-dir dist/release]

cd "$(dirname "${BASH_SOURCE[0]}")/.."

if [[ "$(uname -s)" != "Darwin" ]]; then
    echo "package-macos-app.sh must be run on macOS" >&2
    exit 1
fi

for tool in cargo codesign hdiutil sips iconutil; do
    command -v "$tool" >/dev/null || { echo "Missing prerequisite: $tool" >&2; exit 1; }
done

version="${CANOPY_VERSION:-0.1.0}"
profile="release"
universal=false
out_dir="dist/release"
bundle_id="io.github.canopy-oss.app"
app_name="Canopy"
entitlements="deploy/macos/entitlements.plist"
icon_png="deploy/macos/AppIcon.png"
icon_icns="deploy/macos/AppIcon.icns"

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
        --universal)
            universal=true
            shift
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

stage_dir="$(mktemp -d "${TMPDIR:-/tmp}/canopy-macos-app.XXXXXX")"
trap 'rm -rf -- "$stage_dir"' EXIT

if [[ "$universal" == true ]]; then
    arch_label="universal"
    for target in aarch64-apple-darwin x86_64-apple-darwin; do
        if ! rustup target list --installed | grep -qx "$target"; then
            echo "Installing Rust target ${target}..."
            rustup target add "$target"
        fi
        echo "Building canopy-app-native for ${target} (${profile})..."
        cargo build --locked ${cargo_flags[@]+"${cargo_flags[@]}"} \
            -p canopy-app-native --target "$target"
    done
    bin_path="${stage_dir}/canopy-app-native"
    lipo -create \
        "target/aarch64-apple-darwin/${profile}/canopy-app-native" \
        "target/x86_64-apple-darwin/${profile}/canopy-app-native" \
        -output "${bin_path}"
else
    arch_label="$(uname -m)"
    [[ "$arch_label" == "aarch64" ]] && arch_label="arm64"
    echo "Building canopy-app-native (${profile}, ${arch_label})..."
    cargo build --locked ${cargo_flags[@]+"${cargo_flags[@]}"} -p canopy-app-native
    bin_path="target/${profile}/canopy-app-native"
fi

app_dir="${stage_dir}/dmg-root/${app_name}.app"
mkdir -p "${app_dir}/Contents/MacOS" "${app_dir}/Contents/Resources"
cp "${bin_path}" "${app_dir}/Contents/MacOS/${app_name}"
chmod +x "${app_dir}/Contents/MacOS/${app_name}"

# Build AppIcon.icns from AppIcon.png when present, or use committed AppIcon.icns.
icon_plist_entry=""
if [[ -f "${icon_icns}" ]]; then
    cp "${icon_icns}" "${app_dir}/Contents/Resources/AppIcon.icns"
    icon_plist_entry=$'    <key>CFBundleIconFile</key>\n    <string>AppIcon</string>'
elif [[ -f "${icon_png}" ]]; then
    iconset_dir="${stage_dir}/AppIcon.iconset"
    mkdir -p "${iconset_dir}"
    for size in 16 32 128 256 512; do
        sips -z "${size}" "${size}" "${icon_png}" --out "${iconset_dir}/icon_${size}x${size}.png" >/dev/null
        double=$((size * 2))
        sips -z "${double}" "${double}" "${icon_png}" --out "${iconset_dir}/icon_${size}x${size}@2x.png" >/dev/null
    done
    iconutil -c icns "${iconset_dir}" -o "${app_dir}/Contents/Resources/AppIcon.icns"
    icon_plist_entry=$'    <key>CFBundleIconFile</key>\n    <string>AppIcon</string>'
fi

cat > "${app_dir}/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleDevelopmentRegion</key>
    <string>en</string>
    <key>CFBundleDisplayName</key>
    <string>${app_name}</string>
    <key>CFBundleExecutable</key>
    <string>${app_name}</string>
    <key>CFBundleIdentifier</key>
    <string>${bundle_id}</string>
    <key>CFBundleInfoDictionaryVersion</key>
    <string>6.0</string>
    <key>CFBundleName</key>
    <string>${app_name}</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleShortVersionString</key>
    <string>${version}</string>
    <key>CFBundleVersion</key>
    <string>${version}</string>
${icon_plist_entry}
    <key>LSMinimumSystemVersion</key>
    <string>13.0</string>
    <key>NSHighResolutionCapable</key>
    <true/>
    <key>NSAppTransportSecurity</key>
    <dict>
        <key>NSAllowsLocalNetworking</key>
        <true/>
    </dict>
</dict>
</plist>
EOF

if [[ -n "${APPLE_SIGNING_IDENTITY:-}" ]]; then
    echo "Signing ${app_name}.app with Developer ID (${APPLE_SIGNING_IDENTITY})..."
    codesign --force --deep --options runtime --timestamp \
        --entitlements "${entitlements}" \
        --sign "${APPLE_SIGNING_IDENTITY}" \
        "${app_dir}"
    codesign --verify --deep --strict --verbose=2 "${app_dir}"
else
    echo "Signing ${app_name}.app ad-hoc (set APPLE_SIGNING_IDENTITY for Developer ID signing)..."
    codesign --force --deep --entitlements "${entitlements}" --sign - "${app_dir}"
    codesign --verify --deep --strict "${app_dir}"
fi

mkdir -p "${out_dir}"
rm -rf "${out_dir}/${app_name}.app"
cp -R "${app_dir}" "${out_dir}/${app_name}.app"

ln -s /Applications "${stage_dir}/dmg-root/Applications"
dmg_path="${out_dir}/Canopy-${version}-darwin-${arch_label}.dmg"
rm -f "${dmg_path}"

echo "Creating ${dmg_path}..."
if diskutil image create from --help >/dev/null 2>&1; then
    diskutil image create from \
        --format UDZO \
        --volumeName "${app_name}" \
        "${stage_dir}/dmg-root" \
        "${dmg_path}"
else
    src_mb="$(du -sm "${stage_dir}/dmg-root" | awk '{print $1}')"
    dmg_size_mb=$((src_mb + 64))
    hdiutil create \
        -volname "${app_name}" \
        -srcfolder "${stage_dir}/dmg-root" \
        -fs HFS+ \
        -size "${dmg_size_mb}m" \
        -ov \
        -format UDZO \
        "${dmg_path}" >/dev/null
fi

if [[ -n "${APPLE_SIGNING_IDENTITY:-}" ]]; then
    codesign --force --timestamp --sign "${APPLE_SIGNING_IDENTITY}" "${dmg_path}"

    if [[ -n "${APPLE_NOTARY_PROFILE:-}" ]]; then
        echo "Submitting ${dmg_path} for Apple notarization..."
        notary_args=(--keychain-profile "${APPLE_NOTARY_PROFILE}")
        if [[ -n "${APPLE_NOTARY_KEYCHAIN:-}" ]]; then
            notary_args+=(--keychain "${APPLE_NOTARY_KEYCHAIN}")
        fi
        xcrun notarytool submit "${dmg_path}" \
            "${notary_args[@]}" \
            --wait
        xcrun stapler staple "${dmg_path}"
        xcrun stapler validate "${dmg_path}"
    fi
fi

sha256="$(shasum -a 256 "${dmg_path}" | awk '{print $1}')"
printf '%s  %s\n' "${sha256}" "$(basename "${dmg_path}")" > "${dmg_path}.sha256"

echo "App bundle: ${out_dir}/${app_name}.app"
echo "DMG image:  ${dmg_path}"
echo "SHA256:     ${sha256}"

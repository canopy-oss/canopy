#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."

for tool in cargo xcrun codesign open python3; do
    command -v "$tool" >/dev/null || { echo "Missing prerequisite: $tool" >&2; exit 1; }
done

requested_device="${1:-}"
target="aarch64-apple-ios-sim"
bundle_id="io.github.canopy-oss.app"
app_name="Canopy"
app_dir="target/ios-sim/${app_name}.app"

if ! rustup target list --installed | grep -qx "$target"; then
    echo "Installing Rust target ${target}..."
    rustup target add "$target"
fi

echo "Building canopy-app-native for ${target}..."
SDKROOT="$(xcrun --sdk iphonesimulator --show-sdk-path)" \
    cargo build -p canopy-app-native --target "$target"

bin_path="target/${target}/debug/canopy-app-native"

rm -rf "$app_dir"
mkdir -p "$app_dir"
cp "$bin_path" "${app_dir}/${app_name}"

cat > "${app_dir}/Info.plist" <<EOF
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
    <string>1.0.0</string>
    <key>CFBundleVersion</key>
    <string>1</string>
    <key>LSRequiresIPhoneOS</key>
    <true/>
    <key>MinimumOSVersion</key>
    <string>16.0</string>
    <key>UILaunchScreen</key>
    <dict/>
    <key>UIRequiredDeviceCapabilities</key>
    <array>
        <string>arm64</string>
    </array>
    <key>UISupportedInterfaceOrientations</key>
    <array>
        <string>UIInterfaceOrientationPortrait</string>
        <string>UIInterfaceOrientationLandscapeLeft</string>
        <string>UIInterfaceOrientationLandscapeRight</string>
    </array>
    <key>CFBundleURLTypes</key>
    <array>
        <dict>
            <key>CFBundleURLName</key>
            <string>${bundle_id}</string>
            <key>CFBundleURLSchemes</key>
            <array>
                <string>canopy</string>
            </array>
        </dict>
    </array>
    <key>NSAppTransportSecurity</key>
    <dict>
        <key>NSAllowsLocalNetworking</key>
        <true/>
    </dict>
</dict>
</plist>
EOF

codesign --force --sign - "$app_dir"

sim_json=$(xcrun simctl list devices available -j)
udid_and_name=$(python3 - "$requested_device" "$sim_json" <<'PY'
import json, sys

requested = sys.argv[1].strip().lower()
data = json.loads(sys.argv[2])

candidates = []
for runtime, devices in data.get("devices", {}).items():
    if "iOS" not in runtime:
        continue
    for d in devices:
        if not d.get("isAvailable", False):
            continue
        candidates.append((runtime, d))

if not candidates:
    sys.exit("No available iOS Simulator devices found in Xcode.")

if requested:
    for _, d in candidates:
        if d["name"].lower() == requested or d["udid"].lower() == requested:
            print(f"{d['udid']}\t{d['name']}")
            sys.exit(0)
    for _, d in candidates:
        if requested in d["name"].lower():
            print(f"{d['udid']}\t{d['name']}")
            sys.exit(0)
    sys.exit(f"No iOS Simulator matching '{requested}' found.")

# Prefer an already-booted iPhone, otherwise the first available iPhone, otherwise any iOS device.
iphones = [(rt, d) for rt, d in candidates if "iPhone" in d["name"]]
pool = iphones or candidates
booted = [(rt, d) for rt, d in pool if d.get("state") == "Booted"]
chosen = (booted or pool)[0][1]
print(f"{chosen['udid']}\t{chosen['name']}")
PY
)

udid="${udid_and_name%%$'\t'*}"
device_name="${udid_and_name#*$'\t'}"

echo "Booting iOS Simulator: ${device_name} (${udid})..."
xcrun simctl boot "$udid" 2>/dev/null || true

dev_dir="$(xcode-select -p)"
xcode_contents="$(dirname "$dev_dir")"
if [[ -d "${dev_dir}/Applications/Simulator.app" ]]; then
    open -a "${dev_dir}/Applications/Simulator.app" --args -CurrentDeviceUDID "$udid"
elif [[ -d "${xcode_contents}/Applications/DeviceHub.app" ]]; then
    open -a "${xcode_contents}/Applications/DeviceHub.app"
else
    open -a Simulator --args -CurrentDeviceUDID "$udid" 2>/dev/null || true
fi

xcrun simctl bootstatus "$udid" -b

echo "Installing and launching ${app_name} on ${device_name}..."
xcrun simctl terminate "$udid" "$bundle_id" 2>/dev/null || true
xcrun simctl install "$udid" "$app_dir"
SIMCTL_CHILD_CANOPY_APP_CREDENTIAL_STORE=file xcrun simctl launch --console-pty "$udid" "$bundle_id"

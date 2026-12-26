default:
    @just --list

# Start a local dev environment (default passkey tenant + optional dev/canopy.local.toml); Ctrl-C stops the server.
[continue]
dev:
    #!/usr/bin/env bash
    exec bash scripts/dev.sh

# Regenerate the application API contract.
openapi-generate:
    @document="$(cargo run --quiet --locked -p canopy-server --bin openapi)" && printf '%s\n' "$document" > openapi.json

# Show differences between the committed contract and the server.
openapi-check:
    @cargo run --quiet --locked -p canopy-server --bin openapi | diff -u openapi.json -

# Regenerate the TypeScript plugin SDK wire types and NSH ambient declarations.
plugin-sdk-generate:
    @cargo run --quiet --locked -p canopy-plugin --features ts --bin generate-plugin-sdk-ts

# Run a native Canopy target (e.g. `just run ios` or `just run ios "iPhone 17"`).
run target *args:
    #!/usr/bin/env bash
    set -euo pipefail
    case "{{target}}" in
        ios) exec bash scripts/run-ios.sh {{args}} ;;
        *) echo "Unknown target: {{target}} (supported: ios)" >&2; exit 1 ;;
    esac

# Build a Docker Hub-ready Canopy server container image (pass `push="true"` for multi-arch publish).
docker-build image="canopy/canopy-server" tag="latest" platform="linux/amd64,linux/arm64" push="false":
    #!/usr/bin/env bash
    set -euo pipefail
    if [[ "{{push}}" == "true" ]]; then
        exec docker buildx build \
            --platform "{{platform}}" \
            -t "{{image}}:{{tag}}" \
            --push \
            .
    else
        exec docker buildx build \
            --load \
            -t "{{image}}:{{tag}}" \
            .
    fi

# Package a self-contained release tarball (binaries + bundled plugins) for Homebrew.
package-release version="0.1.0" profile="release" out_dir="dist/release":
    exec bash scripts/package-release.sh --version "{{version}}" --profile "{{profile}}" --out-dir "{{out_dir}}"

# Build and package the macOS Canopy.app bundle and .dmg (pass `universal="true"` for arm64+x86_64).
package-macos-app version="0.1.0" profile="release" universal="false" out_dir="dist/release":
    #!/usr/bin/env bash
    set -euo pipefail
    args=(--version "{{version}}" --profile "{{profile}}" --out-dir "{{out_dir}}")
    if [[ "{{universal}}" == "true" ]]; then
        args+=(--universal)
    fi
    exec bash scripts/package-macos-app.sh "${args[@]}"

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

# Verify the committed TypeScript plugin SDK matches the Rust wire contracts and NSH declarations.
plugin-sdk-check: plugin-sdk-generate
    #!/usr/bin/env bash
    set -euo pipefail
    git diff --exit-code -- canopy-plugin/ts/generated.ts canopy-plugin/types
    untracked="$(git ls-files --others --exclude-standard -- canopy-plugin/ts/generated.ts canopy-plugin/types)"
    if [[ -n "$untracked" ]]; then
        echo "Untracked generated plugin SDK files detected:" >&2
        echo "$untracked" >&2
        exit 1
    fi

# Verify unified release version alignment across Cargo, npm, and Helm (optionally against a git tag).
version-check tag="":
    #!/usr/bin/env bash
    set -euo pipefail
    if [[ -n "{{tag}}" ]]; then
        exec bash scripts/version.sh check --tag "{{tag}}"
    else
        exec bash scripts/version.sh check
    fi

# Bump the unified release version across Cargo, npm, Helm, and Cargo.lock files.
bump-version version:
    exec bash scripts/version.sh bump "{{version}}"

# Run a native Canopy target (e.g. `just run ios` or `just run ios "iPhone 17"`).
run target *args:
    #!/usr/bin/env bash
    set -euo pipefail
    case "{{target}}" in
        ios) exec bash scripts/run-ios.sh {{args}} ;;
        *) echo "Unknown target: {{target}} (supported: ios)" >&2; exit 1 ;;
    esac

# Build a GHCR-ready Canopy server container image (pass `push="true"` for multi-arch publish).
docker-build image="ghcr.io/canopy-oss/canopy-server" tag="latest" platform="linux/amd64,linux/arm64" push="false":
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
package-release version="" profile="release" out_dir="dist/release":
    #!/usr/bin/env bash
    set -euo pipefail
    ver="{{version}}"
    if [[ -z "$ver" ]]; then
        ver="$(bash scripts/version.sh current)"
    fi
    exec bash scripts/package-release.sh --version "$ver" --profile "{{profile}}" --out-dir "{{out_dir}}"

# Build and package the macOS Canopy.app bundle and .dmg (e.g. `just package-macos-app 0.1.0 release true` for universal).
package-macos-app version="" profile="release" universal="false" out_dir="dist/release":
    #!/usr/bin/env bash
    set -euo pipefail
    ver="{{version}}"
    if [[ -z "$ver" ]]; then
        ver="$(bash scripts/version.sh current)"
    fi
    args=(--version "$ver" --profile "{{profile}}" --out-dir "{{out_dir}}")
    if [[ "{{universal}}" == "true" ]]; then
        args+=(--universal)
    fi
    exec bash scripts/package-macos-app.sh "${args[@]}"

# Build host binaries required by the E2E suites.
e2e-build:
    cargo build -p canopy-server --bin canopy-server -p canopy-cli --bin canopy -p canopy-e2e --bin e2e-acp-stdio --bin e2e-stack

# Run live backend HTTP, WebSocket, OAuth, MCP, and ACP integration tests (`profile`: local | distributed).
test-e2e-backend profile="local": e2e-build
    CANOPY_E2E_PROFILE="{{profile}}" cargo test -p canopy-e2e --test 'backend_*' -- --nocapture

# Run black-box CLI smoke tests for every `canopy` and `canopy-server` subcommand (`profile`: local | distributed).
test-e2e-cli profile="local": e2e-build
    CANOPY_E2E_PROFILE="{{profile}}" cargo test -p canopy-e2e --test cli_smoke -- --nocapture

# Run Playwright Chromium Web UI E2E tests (`profile`: local | distributed).
test-e2e-web profile="local": e2e-build
    CANOPY_E2E_PROFILE="{{profile}}" npm --prefix e2e/web test

# Run the full backend + CLI + Web E2E suite for one matrix profile (`local` or `distributed`).
test-e2e profile="local": (test-e2e-backend profile) (test-e2e-cli profile) (test-e2e-web profile)

# Run the full E2E matrix across both `local` (SQLite) and `distributed` (Postgres + Redis) profiles.
test-e2e-matrix: (test-e2e "local") (test-e2e "distributed")

# Layer 1 Kubernetes validation: helm lint, kubeconform schema checks, negative HA tests, and helmfile template.
test-k8s-lint *args:
    exec bash scripts/test-k8s-lint.sh {{args}}

# Layer 2 Kubernetes deployment E2E in an ephemeral kind cluster (Postgres + Redis + S3 + HA Helm install & upgrade).
test-e2e-k8s *args:
    exec bash scripts/test-k8s-e2e.sh {{args}}

default:
    @just --list

# Start a fresh local environment; Ctrl-C stops the frontend, API, and dependencies.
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

# Build the NSH web runtime and wasm-bindgen host bridge into target/nsh-web.
web-build:
    @bash scripts/build-web.sh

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

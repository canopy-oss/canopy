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

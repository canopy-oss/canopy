default:
    @just --list

# Start a fresh local environment; Ctrl-C stops the frontend, API, and dependencies.
[continue]
dev:
    #!/usr/bin/env bash
    exec bash scripts/dev.sh

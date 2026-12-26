# Canopy End-to-End Integration Test Suite

This directory contains the full-stack end-to-end test suite for Canopy, structured into three tiers that run across a **deployment configuration matrix**:

- **`local` profile**: Single `canopy-server` with SQLite, local in-memory event bus, disk object storage, and embedded task worker (no Docker required).
- **`distributed` profile**: `canopy-server migrate`, two stateless `canopy-server serve` nodes (`worker.enabled = false`), and a standalone `canopy-server worker` backed by PostgreSQL + Redis (via `CANOPY_E2E_DATABASE_URL` / `CANOPY_E2E_REDIS_URL` or automatic `testcontainers`).

Both profiles use hermetic network-boundary test doubles:
- **Embedded Ed25519 OIDC IdP** (`e2e/harness/src/oidc.rs`) for real OIDC login, PKCE, JWKS verification, userinfo/photo sync, and multi-tenant flows without Keycloak.
- **Embedded ACP HTTP & stdio agents** (`e2e/harness/src/acp.rs`, `e2e-acp-stdio`) for real `@mention` agent sessions, ephemeral MCP token callbacks into `/mcp`, transcripts, SSE streaming, and cancellation.

## Layout

- `e2e/harness` (`canopy-e2e` crate):
  - **Tier 1 (`tests/backend_*.rs`)**: Live HTTP, WebSocket (`/api/events`, `/api/live/{id}/ws`), SSE (`/api/agents/sessions/{id}/transcript/stream`), OAuth 2.1, MCP (`/mcp`), QuickJS plugin RPC, webhooks, RBAC, tenant isolation, and an OpenAPI coverage gate (`backend_openapi_coverage.rs`) asserting every operation in `openapi.json` is tested.
  - **Tier 2 (`tests/cli_smoke.rs`)**: Black-box process smoke tests of every `canopy-server` and `canopy` CLI subcommand, including `auth login --no-browser`, `plugin new -> build -> dev -> add -> set-root -> invoke`, service accounts, tokens, webhooks, agents, and a PTY smoke test for `canopy tui`.
  - **`e2e-stack` binary**: Launches the full ephemeral stack (or zero-config passkey stack) and emits connection JSON for Playwright.
- `e2e/web` (`@canopy/e2e-web` Playwright package):
  - **Tier 3 (`tests/*.spec.ts`)**: Real Chromium tests covering zero-config WebAuthn passkey onboarding/login (via CDP Virtual Authenticator), OIDC + multi-tenant ProfileRail + OAuth 2.1 consent UI, workspace shell/folders/spaces/SettingsDialog, real-time 2-user Chat + ACP agent, Todo collaboration, simultaneous Loro CRDT Document editing, and `canopy plugin dev` workbench.

## Running Locally

```bash
# First-time setup for Web UI tests:
npm --prefix e2e/web install
npx --prefix e2e/web playwright install chromium

# Run full E2E suite on local (SQLite, single-instance) profile:
just test-e2e local

# Run individual tiers:
just test-e2e-backend local
just test-e2e-cli local
just test-e2e-web local

# Run distributed (PostgreSQL + Redis + 2 nodes + standalone worker) profile (requires Docker):
just test-e2e distributed

# Run the entire local + distributed matrix:
just test-e2e-matrix
```

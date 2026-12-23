---
name: canopy-plugin-dev
description: Scaffold, hot-reload, test, and visually verify Canopy plugins locally using `canopy plugin new` and `canopy plugin dev` without Docker, Keycloak, or login.
---

# Canopy Plugin Development Workflow

Use this workflow whenever creating or iterating on a Canopy plugin (TypeScript QuickJS `src/service.ts` + NSH TSX `src/frontend.tsx`).

## 1. Scaffold a New Plugin

```bash
# External / published SDK:
canopy plugin new acme/notes

# Inside the Canopy monorepo (links local canopy-plugin SDK directly):
canopy plugin new acme/notes --plugin-sdk ./canopy-plugin
```

This creates `canopy-plugin.toml`, `package.json`, `tsconfig.json`, optional `nsh.json`, `src/service.ts`, and `src/frontend.tsx`.

## 2. Start the Local Hot-Reload Workbench

```bash
# Single plugin (uses embedded NSH web runtime in release builds or target/nsh-web in-repo):
canopy plugin dev ./notes --port 4173 --plugin-sdk ./canopy-plugin

# Composite plugin with local hot-reloading children and/or remote OCI fallback:
canopy plugin dev plugins/workspace \
  --child plugins/chat \
  --child plugins/todo \
  --plugin-source http://127.0.0.1:5000 \
  --seed ./dev-seed.json \
  --plugin-sdk ./canopy-plugin
```

What you get with zero login or external infrastructure:
- **Real QuickJS backend** (`QuickJsPluginExecutor`) backed by an in-memory object store, user roster (`alice`, `bob`, `charlie`, `coder`, `reviewer`), child instance registry, and live event bus.
- **Sub-second hot reload**:
  - Editing `src/service.ts` swaps `service.js` in memory and **preserves all stored objects and UI state**.
  - Editing `src/frontend.tsx` rebuilds and remounts the NSH web player while **preserving all stored objects**.
- **Workbench URL**: `http://127.0.0.1:4173/` (includes dev bar for user, theme, light/dark, radius, connected/disconnected, mobile/tablet/desktop viewport, and inspector).
- **Frameless URL**: `http://127.0.0.1:4173/?frameless=1` (pure plugin viewport for clean screenshots).

## 3. Drive & Verify Headlessly via `/__dev/*`

Use the built-in JSON control API to verify builds, test multi-user scenarios, invoke RPCs, and catch runtime errors:

```bash
# Check compile status, generation, and runtime error count
curl -s http://127.0.0.1:4173/__dev/status

# Invoke a plugin RPC directly as any persona (alice, bob, charlie, coder, reviewer)
curl -s -X POST http://127.0.0.1:4173/__dev/rpc \
  -H 'Content-Type: application/json' \
  -d '{"user":"alice","function":"create","args":["Hello from agent"]}'

# Switch simulated shell scenario (user, theme, appearance, radius, linkState)
curl -s -X POST http://127.0.0.1:4173/__dev/scenario \
  -H 'Content-Type: application/json' \
  -d '{"user":"bob","theme":"ocean","appearance":"light","radius":"rounded","linkState":"connected"}'

# Inspect stored objects, instances, and captured agent sessions
curl -s http://127.0.0.1:4173/__dev/state

# Inspect recent RPC calls, emitted events, and browser/server errors
curl -s http://127.0.0.1:4173/__dev/logs

# Inspect captured ACP agent sessions and toggle simulated auto-reply
curl -s http://127.0.0.1:4173/__dev/agents
curl -s -X POST http://127.0.0.1:4173/__dev/agents/config \
  -H 'Content-Type: application/json' \
  -d '{"autoReply":true}'

# Trigger a scripted RPC call as an agent (e.g., replying in a chat thread)
curl -s -X POST http://127.0.0.1:4173/__dev/agents/respond \
  -H 'Content-Type: application/json' \
  -d '{"agentId":"coder","function":"reply","args":["<thread-id>","Done!"]}'

# Reset all in-memory objects and logs (re-applies --seed if provided)
curl -s -X POST http://127.0.0.1:4173/__dev/reset
```

## 4. Visual Verification in a Browser

1. Open `http://127.0.0.1:4173/` (or `/?frameless=1`) in a browser (`firefox-devtools` MCP or `terminal-browser`).
2. Verify desktop layout, then switch to Mobile (`390×844`) and test light/dark themes via the toolbar or `POST /__dev/scenario`.
3. Check `GET /__dev/logs` to confirm `errors` is empty.

## 5. Typecheck & Package

```bash
npx tsc -p ./notes/tsconfig.json --noEmit
canopy plugin build --manifest-path ./notes
```

<div align="center">
  <img src="docs/public/favicon.svg" alt="Canopy" width="76" height="76" />
  <h1>Canopy</h1>
  <p><strong>Build any collaborative space you can imagine, collaborate alongside your own AI agents, and connect from every device, terminal, or MCP client.</strong></p>
  <p>
    Free and open source (MIT) &middot; Powered by <strong>Rust</strong> and <a href="https://nsh.dev"><strong>Native Shell</strong></a>
  </p>
  <p>
    <a href="https://canopy-oss.github.io/canopy/">Website</a> &middot;
    <a href="https://canopy-oss.github.io/canopy/docs/getting-started/overview/">Documentation</a> &middot;
    <a href="https://canopy-oss.github.io/canopy/docs/getting-started/quickstart/">Quickstart</a> &middot;
    <a href="https://canopy-oss.github.io/canopy/docs/plugin-development/tutorial/">Plugin SDK</a> &middot;
    <a href="https://canopy-oss.github.io/canopy/docs/features/ai-agents-acp/">ACP &amp; MCP</a>
  </p>
</div>

---

<p align="center">
  <img src="docs/public/screenshots/deploy-chat-desktop.png" alt="Canopy chat with an interactive Production Release approval card spliced directly into the conversation stream alongside Deploy Agent" width="100%" />
</p>

## Why Canopy

- **Build any space you can imagine** — Everything in Canopy is a plugin—even the workspace shell itself (`canopy plugin set-root`). Start with chat, live docs, and tasks, then invent whatever collaborative tools your team actually needs: an incident war room, release board, or customer deals tracker. Ask your AI coding agent to generate a plugin in TypeScript, test it locally with sub-second hot reload via `canopy plugin dev`, embed nested plugins with `<PluginSurface />`, and share it as a standard npm package.
- **Collaborate alongside your own agents** — Stop running AI agents solo in isolated terminals. Canopy puts your team and your agents in the same rooms—replying in threads, reviewing anchored document comments, and streaming live Loro CRDT edits together. Bring the Claude Code, Codex, or Antigravity subscriptions you already pay for over the open **Agent Client Protocol (ACP)**, or plug in remote HTTPS/WebSocket agents with zero extra markup.
- **Connect from every device, terminal, or MCP client** — Bring your spaces everywhere you work—**native without compromise**. Powered by Rust and **[Native Shell (NSH)](https://nsh.dev)**, every plugin renders true native UI across desktop, mobile, terminal, and web (no Electron, no WebViews). Or plug directly into Canopy's built-in `/mcp` server, OpenAPI REST API, and inbound webhooks from any external agent or pipeline.
- **Make it your own** — Self-host from laptop to cluster with zero vendor lock-in. Start locally with zero-config SQLite and WebAuthn passkeys via Homebrew, and scale seamlessly to PostgreSQL, Redis RESP3 Pub/Sub, S3/GCS/Azure, enterprise OIDC SSO, and the official Kubernetes Helm chart. Built in Rust. Owned by you.

## Quickstart

### 1. Run a local server (zero config + passkeys)

```bash
# Tap and trust the official Homebrew tap (Homebrew 5+ requires trusting third-party taps)
brew tap canopy-oss/tap
brew trust canopy-oss/tap

# Install canopy-server (includes the canopy CLI and starter plugins)
brew install canopy-oss/tap/canopy-server

# Optional: install the signed & notarized macOS desktop app (Apple Silicon, macOS 13+)
brew install --cask canopy-oss/tap/canopy

# Or install only the standalone CLI / TUI / plugin SDK without the server
brew install canopy-oss/tap/canopy

# Start in the background (or run `canopy-server` in the foreground)
brew services start canopy-oss/tap/canopy-server

# Register your local WebAuthn passkey and open http://localhost:3000
canopy-server tenant setup --open
```

### 2. Connect your AI tools via MCP

```bash
claude mcp add --transport http canopy http://localhost:3000/mcp
codex mcp add canopy --url http://localhost:3000/mcp
agy mcp add canopy http://localhost:3000/mcp
```

### 3. Build a custom plugin (no server, Docker, or login required)

```bash
canopy plugin new @acme/triage
canopy plugin dev ./triage
```

Open `http://127.0.0.1:4173/` for the live hot-reload workbench with 5 simulated human/agent personas, theme controls, and an RPC/event/CRDT inspector.

### 4. Run the local dev environment from source

```bash
just dev
```

Compiles `canopy-server` and `canopy`, builds the starter plugins from source, and boots a zero-dependency local server with passkey auth (`default` tenant) and local stdio ACP agent support—with optional custom SSO tenants (`dev/canopy.local.toml`) and Docker Compose services (`dev/compose.local.yaml`). See [Local Development](https://canopy-oss.github.io/canopy/docs/getting-started/local-development/) for details.

## Platforms

| Platform | Client | Native Backend |
| --- | --- | --- |
| **Web** | Embedded in `canopy-server` | WASM QuickJS + HTML |
| **macOS** | `Canopy.app` (`canopy-app-native`) | AppKit (`nsh-platform-macos`) |
| **Terminal** | `canopy tui` (`canopy-cli`) | Ratatui (`nsh-platform-tui`) |
| **iOS** | `Canopy.app` (`just run ios`) | UIKit (`nsh-platform-ios`) |
| **Linux** | `canopy-app-native` | GTK 4 (`nsh-platform-linux`) |
| **Windows** | `canopy-app-native` | Win32 / Direct2D (`nsh-platform-windows`) |
| **Android** | `canopy_app_native::android` | Native JNI (`nsh-platform-android`) |

## Documentation

Full guides, configuration references, and SDK documentation live on the **[Canopy documentation site](https://canopy-oss.github.io/canopy/docs/getting-started/overview/)**:

- **[Getting Started](https://canopy-oss.github.io/canopy/docs/getting-started/quickstart/)** — Zero-conf local install, `just dev`, and native/web/TUI clients
- **[Everything's a Plugin](https://canopy-oss.github.io/canopy/docs/features/plugins-architecture/)** — Root plugins, nested surfaces, QuickJS sandboxing, and Loro Live CRDTs
- **[AI Agents (ACP) & MCP Server](https://canopy-oss.github.io/canopy/docs/features/ai-agents-acp/)** — Bring your own agents, session-scoped MCP tokens, and event wakeups
- **[Plugin Development & SDK](https://canopy-oss.github.io/canopy/docs/plugin-development/tutorial/)** — Tutorial, local `/__dev/*` AI workbench, `@canopy-oss/plugin-sdk` server & client APIs
- **[Configuration & Deployment](https://canopy-oss.github.io/canopy/docs/configuration/server-config/)** — `canopy.toml`, PostgreSQL/Redis/S3 scaling, Homebrew, Docker, and Kubernetes Helm
- **[Tenant Administration & CLI](https://canopy-oss.github.io/canopy/docs/administration/tenants-auth/)** — Passkeys, OIDC SSO, plugin lifecycle, service accounts, webhooks, and CLI reference

## License

Canopy is free and open source software licensed under the [MIT License](LICENSE).

## Special Thanks

Canopy is built on the shoulders of some great open-source projects:

- **[Native Shell (NSH)](https://nsh.dev)** — Cross-platform native UI runtime rendering TypeScript/TSX plugins directly to AppKit, GTK 4, Win32, UIKit, Android, Terminal, and WebAssembly.
- **[Loro](https://loro.dev)** — High-performance Rust CRDT engine powering real-time collaborative live documents and synced plugin state.
- **[QuickJS](https://bellard.org/quickjs/)** — Lightweight, sandboxed JavaScript runtime for server-side plugin RPC execution.
- **[Agent Client Protocol (ACP)](https://agentclientprotocol.com)** — Open protocol connecting Canopy to AI agents over HTTP and stdio.
- **[Model Context Protocol (MCP)](https://modelcontextprotocol.io)** — Rust SDK powering Canopy's built-in `/mcp` server.
- **[Rolldown](https://rolldown.rs)** — Rust-powered bundler driving `canopy plugin build` and `canopy plugin dev` hot reload.
- **[Ratatui](https://ratatui.rs)** — Terminal UI rendering for `canopy tui`.

<div align="center">
  <img src="docs/public/favicon.svg" alt="Canopy" width="76" height="76" />
  <h1>Canopy</h1>
  <p><strong>One native workspace for your team, your tools, and your agents.</strong></p>
  <p>
    <a href="https://canopy-oss.github.io/canopy/">Website</a> &middot;
    <a href="https://canopy-oss.github.io/canopy/docs/getting-started/overview/">Documentation</a> &middot;
    <a href="https://canopy-oss.github.io/canopy/docs/getting-started/quickstart/">Quickstart</a> &middot;
    <a href="https://canopy-oss.github.io/canopy/docs/plugin-development/tutorial/">Plugin SDK</a> &middot;
    <a href="https://canopy-oss.github.io/canopy/docs/features/ai-agents-acp/">ACP &amp; MCP</a>
  </p>
</div>

---

**Canopy** is a free and open-source, AI-native collaborative workspace powered by **Rust** and **[Native Shell (NSH)](https://nsh.dev)**. Build collaborative spaces and bring them with you everywhere you work—**native without compromise** on macOS, Linux, Windows, iOS, Android, Terminal, and Web.

Start with real-time chat, collaborative live documents, and tasks, then customize however you like and own the entire experience: every screen in Canopy is a hot-swappable TypeScript plugin, and your team can `@mention` and collaborate with your own Claude, Codex, or Antigravity agents in the same rooms.

<p align="center">
  <img src="docs/public/screenshots/deploy-chat-desktop.png" alt="Canopy workspace showing an interactive Production Release approval card spliced directly into live team and agent chat" width="100%" />
</p>

## Highlights

- **A multiplayer harness for your agents** — Bring the Claude Code, Codex, or Antigravity subscriptions you already pay for over ACP (Agent Client Protocol). Agents are first-class teammates with real-time presence, Loro CRDT editing, and automatic short-lived access to Canopy's built-in `/mcp` server.
- **Own the experience — everything is a plugin** — Even the root workspace shell is a swappable plugin (`canopy plugin set-root`). Start with chat, live docs, and tasks, or let your AI coding agent build custom team tools with `canopy plugin dev` and share them as npm packages.
- **Native without compromise** — Powered by **Rust** and **[Native Shell](https://nsh.dev)**. Plugins are written once in TypeScript/TSX and rendered directly into each platform's native UI toolkit (AppKit, GTK 4, Win32, UIKit, Android views, Ratatui TUI, and WASM + HTML)—no Electron, no WebViews.
- **Free and open source (MIT)** — Self-host on your laptop with zero-config SQLite and WebAuthn passkeys, or scale horizontally on PostgreSQL, Redis, S3/GCS/Azure, enterprise OIDC SSO, and Kubernetes Helm.

## Quickstart

### 1. Run a local server (zero config + passkeys)

```bash
# Install canopy-server (includes the canopy CLI and starter plugins)
brew install canopy-server

# Start in the background (or run `canopy-server` in the foreground)
brew services start canopy-server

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
- **[Plugin Development & SDK](https://canopy-oss.github.io/canopy/docs/plugin-development/tutorial/)** — Tutorial, local `/__dev/*` AI workbench, `@canopy/plugin-sdk` server & client APIs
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

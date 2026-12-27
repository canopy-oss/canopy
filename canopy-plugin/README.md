# @canopy-oss/plugin-sdk

Official TypeScript SDK for building plugins for **[Canopy](https://github.com/canopy-oss/canopy)** — an open-source, self-hosted collaborative workspace platform where every feature (chat, documents, tasks, and your own tools) is a sandboxed plugin that runs natively across **macOS, Linux, Windows, iOS, Web, and Terminal**.

**[GitHub](https://github.com/canopy-oss/canopy)** · **[Website](https://canopy-oss.github.io/canopy/)** · **[Documentation](https://canopy-oss.github.io/canopy/docs/getting-started/overview/)** · **[Plugin Tutorial](https://canopy-oss.github.io/canopy/docs/plugin-development/tutorial/)**

## Quick start

The fastest way to build a plugin is with the Canopy CLI — it scaffolds a ready-to-run TypeScript project and starts a local hot-reload workbench (no server, Docker, or login required):

```bash
brew install canopy-oss/tap/canopy
canopy plugin new @acme/my-plugin
npm --prefix ./my-plugin install
canopy plugin dev ./my-plugin
```

Or install the SDK directly into an existing plugin project:

```bash
npm install @canopy-oss/plugin-sdk
```

## What's included

| Import path | Purpose |
| --- | --- |
| `@canopy-oss/plugin-sdk/server` | Sandboxed QuickJS server runtime: `CanopyPlugin`, `@service`, `@rpc`, `@param`, `@field`, `@optional`, `@event`, `CanopyError`, `RpcCode` |
| `@canopy-oss/plugin-sdk/client` | Native Shell (NSH) frontend hooks & components: `<CanopyProvider>`, `useCanopy`, `<PluginSurface>`, `useLiveObject`, rich-editor bindings |
| `@canopy-oss/plugin-sdk/live` | Realtime Loro CRDT LiveObject schema & transaction helpers: `liveSchema`, `liveMap`, `liveList`, `liveMovableList`, `liveTree`, `liveText`, `liveCounter`, `buildLiveOps` |
| `@canopy-oss/plugin-sdk/tsconfig.json` | Base TypeScript config (`jsxImportSource: "nsh"`, decorator metadata, and bundled ambient `nsh` / `nsh-longbridge` types) |

## Documentation & links

- **[Plugin Tutorial](https://canopy-oss.github.io/canopy/docs/plugin-development/tutorial/)** — Build, test, and install your first Canopy plugin end to end
- **[Plugin Architecture](https://canopy-oss.github.io/canopy/docs/plugin-development/architecture/)** — How sandboxed QuickJS services and NSH frontends fit together
- **[Server SDK](https://canopy-oss.github.io/canopy/docs/plugin-development/server-sdk/)** & **[Frontend SDK](https://canopy-oss.github.io/canopy/docs/plugin-development/frontend-sdk/)** — Decorators, storage, RPCs, events, and UI hooks
- **[Local Dev Workbench](https://canopy-oss.github.io/canopy/docs/plugin-development/workbench/)** — Hot reload, multi-user switching, and `/__dev/*` inspection API
- **[Realtime CRDTs (LiveObjects)](https://canopy-oss.github.io/canopy/docs/features/realtime-crdts/)** — Collaborative state synced across every connected client
- **[Canopy on GitHub](https://github.com/canopy-oss/canopy)** — Source code, starter plugins (`workspace`, `chat`, `todo`, `document`), issues, and releases
- **[Canopy Quickstart](https://canopy-oss.github.io/canopy/docs/getting-started/quickstart/)** — Run Canopy locally or deploy with Homebrew, Docker, or Kubernetes Helm

## License

MIT — see [LICENSE](https://github.com/canopy-oss/canopy/blob/main/LICENSE).

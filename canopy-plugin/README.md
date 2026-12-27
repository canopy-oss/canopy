# @canopy-oss/plugin-sdk

TypeScript SDK for [Canopy](https://github.com/canopy-oss/canopy) Native Shell (NSH) frontend and QuickJS server plugins.

## Installation

```bash
npm install @canopy-oss/plugin-sdk
```

Or scaffold a complete plugin project with the Canopy CLI:

```bash
brew install canopy-oss/tap/canopy
canopy plugin new @acme/my-plugin
canopy plugin dev ./my-plugin
```

## Subpath exports

- `@canopy-oss/plugin-sdk/server` — QuickJS server plugin runtime (`CanopyPlugin`, `@service`, `@rpc`, `@param`, `@field`, `@optional`, `@event`, `CanopyError`, `RpcCode`)
- `@canopy-oss/plugin-sdk/client` — NSH frontend hooks and components (`<CanopyProvider>`, `useCanopy`, `<PluginSurface>`, `useLiveObject`, editor bindings)
- `@canopy-oss/plugin-sdk/live` — Loro CRDT LiveObject schema builders (`liveSchema`, `liveMap`, `liveList`, `liveMovableList`, `liveTree`, `liveText`, `liveCounter`, `buildLiveOps`)
- `@canopy-oss/plugin-sdk/tsconfig.json` — Base TypeScript configuration with `jsxImportSource: "nsh"`, decorator metadata, and bundled ambient `nsh` / `nsh-longbridge` declarations

## Documentation

See the [Canopy Plugin Development Guide](https://canopy-oss.github.io/canopy/docs/plugin-development/architecture/).

## License

MIT

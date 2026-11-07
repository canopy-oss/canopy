# Canopy plugin tools

Requires Rust, `wasm32-unknown-unknown` (plus `wasm32-wasip2` for server components), and Dioxus CLI 0.7.x:

```sh
rustup target add wasm32-unknown-unknown wasm32-wasip2
cargo install dioxus-cli --version 0.7.10 --locked
cargo install --path canopy-cli
```

Build a release browser plugin and publish it to a development registry:

```sh
canopy plugin build --manifest-path plugins/hello_world/Cargo.toml
canopy plugin push plugins/hello_world/target/hello_world-0.1.0.oci \
  localhost:5000/canopy/hello-world:0.1.0 --plain-http
```

Build output defaults to `<cargo-target-directory>/<name>-<version>.oci`, a
standard OCI Image Layout directory containing `oci-layout`, `index.json`, and
`blobs/sha256`. `--output` selects a **new** directory; existing layouts are
never overwritten. Use `--package` and `--bin` for ambiguous Cargo selections.

The manifest has artifact type `application/vnd.canopy.plugin.v1`, a config of
type `application/vnd.canopy.plugin.config.v1+json`, and one deterministic
`application/vnd.oci.image.layer.v1.tar+gzip` browser-asset layer. Config includes
schema 1, Cargo name/version/description, runtime `canopy-dioxus-web-v1`,
`asset_base_path`, and `entrypoint.module`/`entrypoint.wasm`. Every plugin also
builds a `wasm32-wasip2` server component from the same binary target using its
`server` feature, packaged at `_server/plugin.wasm` and identified by `server_component`. The
server component shares the verified OCI layer but is excluded from public
asset serving.

The builder includes the complete generated public directory: `index.html`,
JavaScript bootstrap and glue, Wasm, and other assets. Canopy serves the plugin's
HTML unchanged at `/plugins/<name>/<version>/`; the plugin owns its HTML/head
content and initialization. JS/Wasm metadata still comes from Dioxus's build
manifest, not filename heuristics. Build mode is release, web, and non-fullstack.
Asset paths are always `/plugins/<name>/<version>/files`; `--base-path` is no
longer supported. Packages must contain `index.html` and both manifest entrypoints.
Old bundles that excluded HTML must be rebuilt and published under a new version
(or use a fresh cache for local development).

Identical public files and metadata produce identical layouts. Tar paths are
sorted with fixed mode, ownership, and timestamps, and gzip timestamps are zero.
Links and unsafe paths are rejected. The public build output is cleaned before
compilation; Cargo compilation caches remain available. Failed builds or
packaging never publish a partial layout.

`push` verifies the layout and extracted contract, uploads blobs, then publishes
the manifest. It prints the digest reference. This milestone supports anonymous
registries, including registries that issue anonymous bearer tokens. Private
registry credentials are deferred. HTTPS is the default; the
explicit `--plain-http` flag is for a development registry.

ORAS can copy the same layout without Canopy:

```sh
oras copy --from-oci-layout --to-plain-http \
  plugins/hello_world/target/hello_world-0.1.0.oci:0.1.0 \
  localhost:5000/canopy/hello-world:0.1.0
```

See [the runtime guide](../docs/plugins.md) for server configuration and caching.

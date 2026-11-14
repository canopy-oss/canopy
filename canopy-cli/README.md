# Canopy plugin tools

Install the `wasm32-unknown-unknown` Rust target, Dioxus CLI 0.7.x, and
`wasm-tools`:

```sh
rustup target add wasm32-unknown-unknown
cargo install dioxus-cli --version 0.7.10 --locked
cargo install wasm-tools --locked
cargo install --path canopy-cli
```

Build a plugin directory and publish it through Canopy's registry implementation:

```sh
canopy plugin build --name canopy/hello_world --manifest-path plugins/hello_world/Cargo.toml
canopy plugin push plugins/hello_world/target/hello_world-0.1.0.plugin \
  localhost:5000/canopy/hello_world:0.1.0 --plain-http
```

`--name` is the published `namespace/plugin` identity. The version comes from
Cargo. `--package` and `--bin` select the Cargo package and browser binary when
ambiguous. The package must define `web` and `server` features, a browser binary,
and a library with `crate-type = ["cdylib"]` implementing the async server export.

The default output is `<cargo-target-directory>/<package>-<version>.plugin`:

```text
hello_world-0.1.0.plugin/
  plugin.json             # name and version used for browser asset paths
  files/
    index.html
    assets/...
    server.wasm
```

`--output` selects a new destination; existing destinations are never overwritten.
The builder cleans stale Dioxus public output, validates its manifest entrypoints,
and copies the complete public tree. It compiles the server library for
`wasm32-unknown-unknown` and wraps it with `wasm-tools component new`, avoiding the
WASI CLI/I/O imports introduced by the former binary build. Completed output is
published from a temporary directory only after both builds succeed.

Browser assets use `/plugins/<namespace>/<plugin>/<version>/files` as their base
path. Publishing must use the same name and version recorded by the build.
The local `plugin.json` is not uploaded as an asset. `PluginPublisher` supplies
the registry config and streams the files into its OCI layer; the CLI does not
create an OCI Image Layout or implement archive/registry transport itself.

Only regular files are accepted. Publishing supports anonymous registries with
HTTPS by default; `--plain-http` applies only to the selected registry host.

See [the runtime guide](../docs/plugins.md) for routing and storage behavior.

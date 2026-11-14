# Hello world plugin

The browser binary uses Dioxus and `PluginRpcClient`. The server library
implements the async component export and shares the payload types in
`src/protocol.rs`.

Install Dioxus CLI 0.7.x, `wasm-tools`, and the `wasm32-unknown-unknown` Rust target.
Build and publish from the repository root:

```sh
cargo run -p canopy-cli -- plugin build --name canopy/hello_world --manifest-path plugins/hello_world/Cargo.toml
cargo run -p canopy-cli -- plugin push plugins/hello_world/target/hello_world-0.1.0.plugin localhost:5000/canopy/hello_world:0.1.0 --plain-http
```

Open the host with `?instance_id=<uuid>` to select an existing plugin instance
in the signed-in tenant. Root-instance discovery is not implemented yet, and RPC
resolution still uses the service's `1.0` version placeholder. Selecting a target
therefore requires an instance and published version matching that resolver.

The server component exposes only the application API it implements and imports
only the capabilities it uses. The host permits tenant-scoped storage, WASI
clocks, and WASI randomness.

See [the CLI guide](../../canopy-cli/README.md) and
[the runtime guide](../../docs/plugins.md).

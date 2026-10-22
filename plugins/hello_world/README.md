# Hello world plugin

Run locally from this directory:

```sh
dx serve --web
```

Build and publish from the repository root:

```sh
cargo run -p canopy-cli -- plugin build --manifest-path plugins/hello_world/Cargo.toml
cargo run -p canopy-cli -- plugin push plugins/hello_world/target/hello_world-0.1.0.oci localhost:5000/canopy/hello-world:0.1.0 --plain-http
```

The package includes Dioxus's generated `index.html`, JavaScript, Wasm, and other
public assets. Canopy serves that HTML at `/plugins/hello_world/0.1.0/`. Dioxus
owns the bootstrap; no additional bootstrap or JavaScript bridge is injected.
The `canopy-plugin` crate's `web` feature provides the connection handshake,
loading boundary, and RPC client. Start the plugin with
`canopy_plugin::launch(App)` and access its connected client from components with
`use_context::<canopy_plugin::SharedRpcClient>()`. The example owns its `App`,
echo request/response types, and `echo_rpc_call`; the shared crate handles the
transport.

Use a new version/output directory for subsequent releases. For the full local
build, publish, and server flow with a fresh cache, run `just dev` from the
repository root. See [the runtime guide](../../docs/plugins.md).

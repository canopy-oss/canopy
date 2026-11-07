# Hello world plugin

Run `just dev` from the repository root for the complete application. Sign in
with tenant `acme` and the local Keycloak account (`alice` / `alice-dev-password`),
enter a message, and click **Test RPC Function**. The response comes from the
server Wasm component and starts with **Hello from server Wasm! You sent:**.
A standalone `dx serve` does not supply the parent host or server RPC runtime.

Prerequisites include Dioxus CLI 0.7.x and both Rust targets:

```sh
rustup target add wasm32-unknown-unknown wasm32-wasip2
```

Build and publish from the repository root:

```sh
cargo run -p canopy-cli -- plugin build --manifest-path plugins/hello_world/Cargo.toml
cargo run -p canopy-cli -- plugin push plugins/hello_world/target/hello_world-0.1.0.oci localhost:5000/canopy/hello-world:0.1.0 --plain-http
```

The same binary target builds the Dioxus browser bundle with `web` and the server
component with `server`. Both are required in every plugin package.
`src/main.rs` uses `PluginRpcClient::send_request("echo", request)`;
`src/server.rs` implements the WIT export, dispatches `echo`, and returns JSON.
`src/protocol.rs` holds the shared payload types. The server compiles the cached
component once and creates a fresh instance per request.

Use a new version/output directory for subsequent releases. `just dev` creates
a fresh layout and cache so local rebuilds can reuse the development version.
See [the runtime guide](../../docs/plugins.md) for architecture and integration tests.

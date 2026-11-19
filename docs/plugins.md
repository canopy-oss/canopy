# Plugins

Canopy plugins contain a Dioxus browser application and an async WebAssembly
server component. `canopy-plugin` generates guest bindings from the shared WIT;
`canopy-plugin-registry` owns the OCI transport; `canopy-plugin-cache` provides a
read-through cache. The CLI creates a plain directory and hands its file stream
to `PluginPublisher`. There is no separate plugin-package crate or OCI layout
step.

## Build and publish

See [the CLI guide](../canopy-cli/README.md) for prerequisites and options.

```sh
cargo run -p canopy-cli -- plugin build --name canopy/hello_world --manifest-path plugins/hello_world/Cargo.toml
cargo run -p canopy-cli -- plugin push plugins/hello_world/target/hello_world-0.1.0.plugin localhost:5000/canopy/hello_world:0.1.0 --plain-http
```

Plugin names have the form `namespace/plugin`, with lowercase letters, digits,
and internal underscores in each component. Versions are OCI tags. Browser
asset paths are fixed at build time, so the publish identity must match the
build's name and version.

The package defines `web` and `server` Cargo features, a browser binary, and a
`cdylib` server library. The CLI builds the library for `wasm32-unknown-unknown`
and uses `wasm-tools component new` to produce `server.wasm`. This avoids the
WASI CLI/I/O imports introduced by a `wasm32-wasip2` binary. The shared WIT
export is `invoke: async func(name, args) -> result<string, plugin-error>`.

## Server configuration and assets

`canopy.toml` specifies an OCI root reference, registry hosts, session settings,
and an optional cache directory. The root reference must have a valid plugin
name and tag; digest-pinned references are not supported by the new cache.
Registries are searched in configured order. HTTPS is the default, with explicit
per-host HTTP exceptions for development.

The runtime root route reports the configured name, version, and document URL.
An optional `root_instance_id` supplies the default RPC target; it does not
create that instance. `just dev` seeds and selects `canopy/todo` for the acme tenant. Runtime cache data defaults to
`target/plugin-cache`, relative to the configuration file. The disk cache
currently has no eviction policy; the retained `max_bytes` setting is not yet
enforced by this storage implementation.

Asset routes use `/plugins/{namespace}/{name}/{version}/` for the document and
`/plugins/{namespace}/{name}/{version}/files/{path}` for files. They stream from
the shared read-through cache. The document runs in a script-only iframe sandbox
with a restrictive Content Security Policy. `server.wasm` and the legacy
`_server/` directory cannot be served through these routes.

The cache has no per-file size or digest metadata. Asset responses therefore
omit ETag and explicit Content-Length headers, and the root response has no
manifest digest. Documents use `no-store`; versioned files use immutable caching.

## RPC and storage

`canopy-rpc` defines `RpcRequest { request_id, function, data }` and
`RpcResponse { request_id, code, data }`. Plugin browser code sends requests
through a dedicated MessagePort to the host. The host forwards requests to the
Dioxus server function at `POST /api/rpc` with this body:

```json
{
  "instance_id": "00000000-0000-0000-0000-000000000002",
  "data": {
    "request_id": "00000000-0000-0000-0000-000000000003",
    "function": "echo",
    "data": { "message": "hello" }
  }
}
```

The host page accepts the explicit target through `?instance_id=<uuid>`.
This overrides the configured `root_instance_id`, which the host uses when no
query parameter is supplied. Each instance stores a plugin name (`namespace/plugin`)
and an explicit version. RPC uses both to load the server module. Root-instance
discovery and selecting the displayed plugin from an instance remain future work.

The endpoint requires a verified Canopy session and takes the tenant ID from
that session. Instance lookup and every storage operation use that tenant.
Missing/invalid credentials produce HTTP 401; malformed instance IDs produce
HTTP 400. Successful HTTP calls preserve the RPC envelope and request ID.
Unknown instances/functions produce RPC 404, incompatible arguments produce
400, capacity exhaustion produces 503, and execution timeout produces 504.
Internal failures are logged and return a generic RPC 500 message.

`canopy_services::rpc::PluginService` opens `server.wasm` through the cache and
compiles it off the async worker. The engine and linker are shared. Each request
gets a fresh store, resource table, and component instance. Compiled-component
caching remains future work.

Storage imports use the component async ABI. Plugin authors can await individual
put/get/query/delete operations or join independent operations concurrently. Host
callbacks release access to component state while awaiting the database.

Only WASI clocks and randomness are linked. Filesystem, environment, stdio, and
network interfaces remain unresolved. Limits include 16 concurrent executions,
10 million fuel units, a five-second execution deadline, 64 MiB per linear
memory (up to four memories), 64 MiB component bytes, and 1 MiB JSON arguments
and successful results. Invalid components fail on invocation.

## Validation

```sh
cargo test -p canopy-cli
cargo test -p canopy-plugin-registry --lib
cargo test -p canopy-plugin-cache
cargo test -p canopy-services
cargo test --no-default-features --features server --lib
cargo check --target wasm32-unknown-unknown
```

RPC tests build a real async library component using the installed Rust wasm
target and `wasm-tools`. They verify concurrent storage calls, tenant separation,
HTTP authentication and targeting, and the WASI capability boundary. Registry
integration tests additionally require a Docker-compatible daemon.

See [canopy/todo](../plugins/todo/README.md) for the development root plugin and
its database-backed component integration test.

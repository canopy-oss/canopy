# OCI plugins

Canopy builds a normal release Dioxus web bundle into an OCI artifact. The
registry distributes it; Canopy downloads, validates, extracts, and serves it
locally. Browsers never contact the registry.

## Development flow

From the repository root, run:

```sh
just dev
```

Prerequisites: Rust, a running Docker daemon with Docker Compose v2 supporting
`up --wait`, [just](https://just.systems) 1.54 or newer, Dioxus CLI 0.7.x, and the browser target:

```sh
rustup target add wasm32-unknown-unknown wasm32-wasip2
cargo install dioxus-cli --version 0.7.10 --locked
```

`just dev` starts the OCI registry on `localhost:5000` and SurrealDB on
`localhost:8000`, waits for their health checks, builds and publishes hello world,
then runs the root fullstack app with `dx serve` at `http://localhost:3000/`.
Dioxus compiles the web and native server targets, manages the server process,
and handles RSX hot reload and rebuilds for other Rust changes. Extra arguments
to `bash scripts/dev.sh` are forwarded to `dx serve`. The experimental
`--hot-patch` flag currently fails with the installed compiler's Wasm exception
handling output, so it is not enabled by default.

Open `http://localhost:3000/`; the host frames the published plugin. Ctrl-C or
SIGTERM stops Dioxus and its server, then removes the Compose containers and
volumes. Startup/build/publish failures also clean up the dependencies and
preserve the failure exit code. Ports 3000, 5000, and 8000 must be free. Dioxus
chooses the internal server port. The database is in memory and resets on each run.

Each run uses a temporary OCI layout, server configuration, and plugin cache,
all removed on exit. This lets you rebuild version `0.1.0` after editing the
plugin without conflicting with a previous cache entry. Cargo and Dioxus build
caches remain available. The launcher uses the CLI from this checkout; installing
the Canopy CLI separately is unnecessary.

To run the steps manually, start the dependencies with
`docker compose up -d --wait`, then:

```sh
cargo run -p canopy-cli -- plugin build --manifest-path plugins/hello_world/Cargo.toml
cargo run -p canopy-cli -- plugin push plugins/hello_world/target/hello_world-0.1.0.oci localhost:5000/canopy/hello-world:0.1.0 --plain-http
CANOPY_CONFIG=canopy.toml dx serve --web --fullstack true --package canopy --bin canopy --addr 127.0.0.1 --port 3000
```

Stop the manual environment with `docker compose down --volumes`. Manual builds
need a new output layout each time and must respect the cache's immutable-version
policy described below. Plugin signaling is implemented by the Rust host and
plugin code. The server does not inject an RPC bridge. The package also contains
hello_world’s server component, executed by Wasmtime for named RPC requests.

## Configuration

```toml
root_plugin = "localhost:5000/canopy/hello-world:0.1.0"
public_origin = "http://localhost:3000"

[[registries]]
host = "localhost:5000"
plain_http = true

[[registries]]
host = "ghcr.io"

[plugin_cache]
directory = "./cache/plugins"
max_bytes = 1073741824
```

The default file is `./canopy.toml`; `CANOPY_CONFIG` selects another. Relative cache
paths are resolved against the configuration file's directory. Registry hosts
are an allowlist and use HTTPS unless explicitly set to HTTP. The root accepts a
fully qualified tag or SHA-256 digest reference. There is no application
authentication or private registry credential configuration yet.

`public_origin` is the browser-facing HTTP(S) origin, with no path. Configure it
when a reverse proxy rewrites `Host`, as Dioxus's development proxy does, so the
plugin CSP permits assets at the browser's address. If omitted, CSP uses the
request's `Host`. Open the app at the configured origin (in development,
`localhost:3000`, rather than `127.0.0.1:3000`).

Restart the server to apply configuration changes; router hot patches reuse the
existing plugin cache lock and repository connection. Tags resolve once at startup
and all subsequent downloads use that manifest digest. Publish a new version when bytes
change. The local cache rejects a different digest for a known name/version.
Across replicas, immutable version tags are an operator/publisher convention;
there is no shared lockfile or resolution database. A digest reference can be
used when stronger deployment pinning is desired.

## Cache lifecycle

Each server owns an exclusive local cache directory:

```text
cache/plugins/
  cache.lock
  references/<reference-hash>.json
  bundles/<manifest-hash>/
    record.json
    files/...
  staging/...
```

Completed bundles contain config and a verified file inventory. No compressed
archives or raw OCI blobs are retained. Cache hits reuse the whole bundle;
different versions may duplicate files. Asset requests stream files and never
initiate downloads. Startup checks cached files against their inventory.

Preparation downloads to staging, verifies digests/sizes, safely extracts, then
atomically publishes a complete bundle. Startup removes abandoned staging files;
normal failures clean their temporary directory. Limits are 1 MiB for OCI
metadata, 256 MiB for a compressed layer, 512 MiB for extracted files, and 10,000
archive entries. The cache budget also limits extracted root size. These are
v1 contract limits; increase them in the shared package module if needed.

The budget counts completed bundle files and records, excluding temporary
preparation space. Provision room for the compressed download and extraction
in addition to the budget. Startup removes least-recently-used inactive bundles
when necessary, and protects the selected root. A root larger than the budget
fails startup. Reference records for evicted bundles are removed. No background
GC or shared-blob accounting is needed.

A transport outage allows startup from the last complete cached resolution of
the configured reference. Registry rejection, missing upstream content, digest
mismatch, or invalid packages do not fall back. Losing the cache requires the
registry to be available. A successfully running server uses only local files.

## HTTP and browser boundary

- `/api/runtime/root`: name, version, digest, and plugin page entrypoint; revalidated.
- `/plugins/<name>/<version>/`: plugin's generated `index.html`, streamed unchanged; not cached.
- `/plugins/<name>/<version>/files/<path>`: inventory-approved static files,
  correct MIME type, ETag, and immutable caching.

The host frames the plugin with `sandbox="allow-scripts"`, without
`allow-same-origin`. The plugin page's response CSP also enforces sandboxing on
direct navigation. It permits the plugin's scripts (including inline bootstrap),
Wasm, and assets from that version's asset directory. Asset responses allow
credential-free CORS for opaque-origin module and Wasm loading. Direct navigation
to files, including `/files/index.html`, has a restrictive sandbox CSP; use the
plugin page entrypoint to run the application.

Builds package the complete Dioxus public output, including generated HTML and
JavaScript. The plugin owns its bootstrap and HTML/head content; Canopy streams
the document without rewriting it or injecting host/bridge scripts. Signaling is
owned by the Rust host and plugin implementations.

Old packages and cached bundles without `index.html` are rejected. Rebuild and
publish a new version, or use a fresh cache for local development.

Assets are publicly reachable on the server while authentication is deferred.
Long-lived caching relies on the immutable-version convention. Reverse proxies
must expose the normal root-relative `/plugins/` and `/api/` routes; no wildcard
DNS, separate plugin origin, Dioxus patch, or digest-based browser path is needed.

The root `canopy` crate is the single fullstack entrypoint. `src/lib.rs`
constructs the Dioxus router and adds the plugin and runtime route modules;
`src/main.rs` selects server startup or browser bootstrap by feature.

- `canopy-server-repositories` owns storage traits and their implementations.
  `PluginRepository` is backed by `CachedPluginRepository`, which handles OCI
  resolution, verified extraction, disk caching, and the exclusive cache lock.
- `canopy-services` owns `PluginService` and `RuntimeService`, with boxed
  repository dependencies. Plugin serving policy and runtime descriptors live
  here. This crate is server-only and has no feature flags.
- The route modules own serializable API request/response types, available on
  both targets. Server-only `From` implementations convert service results into
  those response types; services own their types independently.
- The root `canopy` crate owns the host component in `src/app.rs` and browser
  bootstrap in `src/bootstrap.rs`. The component uses the typed Dioxus
  `/api/runtime/root` server function and its route response directly.

Resources are prepared once per process and reused when the router is rebuilt.
Dioxus owns the listener, static assets, SSR, hydration, and development hot
reload. The root descriptor is fetched with `use_server_future` and carried
through hydration, without browser API calls during SSR. The iframe mounts after
hydration so the host message listener is ready before the plugin starts.

For production, use `dx build --web --release --fullstack true --package canopy
--bin canopy`. Deploy the generated native server with its adjacent `public/`
directory and configure `CANOPY_CONFIG`, `IP`, and `PORT`. That executable serves
the host frontend, `/api/`, and `/plugins/` on one origin. `CANOPY_ADDR` and the
standalone `canopy-server` executable are replaced by Dioxus's server entrypoint.

## Future Helm deployment

Mount `canopy.toml` read-only and a separate writable, disk-backed `emptyDir` for
`plugin_cache.directory`. Persistent storage is optional; each process requires
its own cache directory. Readiness should probe `/api/health`, which only becomes
reachable after the root and repository are prepared. No sticky sessions are
needed when replicas use the same immutable version.

An OCI pull-through mirror such as `oci-registry` can be an optional deployment
component. Kubernetes image volumes may suit pre-provisioned roots in the future,
but the portable runtime does not require containerd access or cluster features.

## RPC request flow

`canopy-rpc` defines `RpcRequest { request_id, function, data }` and
`RpcResponse { request_id, code, data }`. Payloads are JSON-compatible values;
request IDs correlate concurrent calls. A successful application response has a
2xx code, a plugin error has a 4xx/5xx code, and a transport failure has no code.
The Dioxus HTTP endpoint returns this envelope; its HTTP status is independent of
the application code. The typed client checks the response ID and code before
deserializing the result.

Plugins use `canopy_plugin::launch(App)` and obtain `PluginRpcClient` from Dioxus
context. Calling `client.send_request("echo", request).await` sends the envelope
through a dedicated MessagePort to the browser host. The host forwards it to
`POST /api/rpc` and relays the response unchanged. Canceled plugin calls release
their pending entries; transport failures return errors to their callers.

The endpoint delegates to `RpcService`, which invokes the configured root plugin.
The caller chooses a function, not an arbitrary plugin or filesystem path.
At startup the service reads the server component from the verified plugin cache,
checks its inventory digest, compiles it once, and retains the component and
resolved imports for the process lifetime. The root is pinned by manifest digest;
there is no registry access, disk read, or compilation on the request path.

Every call receives a fresh Wasmtime store and instance. Limits are 16 concurrent
calls, 10 million fuel units, a five-second execution deadline, 64 MiB per linear
memory (at most four memories), and 1 MiB JSON arguments/results. Fuel yields let
the async executor enforce deadlines even during guest computation. WASI does not
inherit host files, environment, stdio, or network access. Server components are
limited to 64 MiB before compilation. Compilation and interface validation fail
startup if a declared component is invalid.

The WIT export is `invoke(name, args) -> result<string, plugin-error>`, with JSON
arguments/results. Request IDs remain in the host transport. The component uses
a synchronous WIT export and the host invokes it through Wasmtime's async API.
The existing storage interface is reserved for future tenant-scoped bindings;
the RPC world currently imports no application storage. RPC authorization and
plugin selection beyond the configured root are also future work.

## Building server components

Every plugin defines `web` and `server` Cargo features. The CLI builds the same
binary target twice: the browser with Dioxus, then the server with:

```sh
cargo build --bin hello_world --release --target wasm32-wasip2 --no-default-features --features server
```

Use `canopy-plugin/server` for WIT bindings and implement `CanopyServerPlugin`.
Export the implementation with `canopy_plugin::canopy_server_plugin!(YourPlugin)`.
The CLI places the component at `_server/plugin.wasm` in the OCI layer and sets
`server_component` in the package config. This file participates in package and
cache integrity validation but cannot be fetched through the public asset route.
Both client and server entrypoints are required. Packages without a server
component must be rebuilt.

hello_world builds `src/main.rs` for both targets. Its `server` feature includes
`src/server.rs`; the browser and server share the echo payload types. Enter a message and click
**Test RPC Function**; the response
starts with **Hello from server Wasm! You sent:** and includes the entered text.

Run the backend integration check without Docker after building the component:

```sh
cargo build --manifest-path plugins/hello_world/Cargo.toml --bin hello_world --release --target wasm32-wasip2 --no-default-features --features server
cargo test -p canopy --no-default-features --features server live_wasm_rpc_through_oci_cache_and_http -- --ignored
```

It packages the real component, pulls it through a local test registry, stops the
registry, reopens the verified disk cache, then checks concurrent HTTP RPC calls,
function/argument errors, and denial of public access to the server component.
Use `just dev` for the complete browser, registry, authentication, and server flow.

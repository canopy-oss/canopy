# OCI browser plugins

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
rustup target add wasm32-unknown-unknown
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
plugin code. The server does not inject an RPC bridge. Backend Wasm execution is
not implemented.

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

`canopy-rpc` provides `RpcClient<B>` and the `RpcRequestBus` trait, with
JSON-compatible payloads and typed request/response serialization. The crate has
no browser or Dioxus dependency.

Plugins use `canopy_plugin::launch(App)` and obtain `SharedRpcClient` from Dioxus
context. This is an `Rc<RpcClient<PluginRequestBus>>`. The plugin announces it is
ready, and the host verifies the sender against the root iframe before
transferring a dedicated `MessagePort`. Plugin requests carry IDs so concurrent
responses can be matched to their callers; canceled futures release their pending
entries.

The host forwards every registered plugin request through its shared
`RpcClient<HostRequestBus>`. `HostRequestBus` invokes the Dioxus HTTP server
function at `POST /api/rpc`; the backend currently ignores the request payload
and returns `{"message":"request received"}`. The host sends either that response
or a transport error back over the plugin's message channel. Host components can
also obtain `SharedHostRpcClient` from context and call the same backend directly.
Payloads must be JSON-compatible; browser objects are not supported across the
HTTP boundary. Request deadlines and automatic reconnection are not implemented.

The Canopy host must run as the top-level window. Host HTML responses include
`Content-Security-Policy: frame-ancestors 'none'` and `X-Frame-Options: DENY`.
Plugin pages retain their existing framing and sandbox policies. Plugins connect directly to `window.top()` and do
not install child request listeners. The host's persistent handshake listener
creates a separate request callback for each accepted message port.

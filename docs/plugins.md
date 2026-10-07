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
then runs the server at `http://localhost:3000/`. Ctrl-C or SIGTERM stops the
server and removes the Compose containers and volumes. Startup/build/publish
failures also clean up the dependencies and preserve the failure exit code.
These ports must be free. The database is in memory and resets on each run.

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
cargo run -p canopy-server -- --config canopy.toml
```

Stop the manual environment with `docker compose down --volumes`. Manual builds
need a new output layout each time and must respect the cache's immutable-version
policy described below. The example button makes an echo RPC through the
host's MessageChannel. Backend Wasm execution is not implemented.

## Configuration

```toml
root_plugin = "localhost:5000/canopy/hello-world:0.1.0"

[[registries]]
host = "localhost:5000"
plain_http = true

[[registries]]
host = "ghcr.io"

[plugin_cache]
directory = "./cache/plugins"
max_bytes = 1073741824
```

The default file is `./canopy.toml`; `--config` selects another. Relative cache
paths are resolved against the configuration file's directory. Registry hosts
are an allowlist and use HTTPS unless explicitly set to HTTP. The root accepts a
fully qualified tag or SHA-256 digest reference. There is no application
authentication or private registry credential configuration yet.

Restart to apply configuration changes. Tags resolve once at startup and all
subsequent downloads use that manifest digest. Publish a new version when bytes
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

- `/api/runtime/root`: name, version, digest, and shell entrypoint; revalidated.
- `/plugins/<name>/<version>/`: controlled HTML shell; not cached.
- `/plugins/<name>/<version>/files/<path>`: inventory-approved static files,
  correct MIME type, ETag, and immutable caching.

The host frames the plugin with `sandbox="allow-scripts"`, without
`allow-same-origin`. Shell response CSP also enforces sandboxing on direct
navigation. Asset responses allow credential-free CORS for opaque-origin module
and Wasm loading. Uploaded assets cannot become unsandboxed host documents when
navigated to directly. The host bridge is established before importing the
release module; Dioxus's generated glue initializes it exactly once.

RPC uses the existing `{data: string}` contract, request IDs, 30-second timeouts,
64 KiB string limits, and a maximum of 128 outstanding requests per frame. The
initial host capability is an echo, with no object or server-Wasm permissions.
Frame messages are matched to their expected window; the subsequent protocol
uses a dedicated MessagePort. Removing a frame closes its channel.

Assets are publicly reachable on the server while authentication is deferred.
Long-lived caching relies on the immutable-version convention. Reverse proxies
must expose the normal root-relative `/plugins/` and `/api/` routes; no wildcard
DNS, separate plugin origin, Dioxus patch, or digest-based browser path is needed.

The server provides a minimal host page without a separate host build. The
workspace Dioxus host entrypoint uses the same bootstrap script when integrated
with a deployment exposing these server routes. A future native webview can use
the same HTTP bundle and bridge contract; it is not implemented here.

## Future Helm deployment

Mount `canopy.toml` read-only and a separate writable, disk-backed `emptyDir` for
`plugin_cache.directory`. Persistent storage is optional; each process requires
its own cache directory. Readiness should probe `/api/health`, which only becomes
reachable after the root and repository are prepared. No sticky sessions are
needed when replicas use the same immutable version.

An OCI pull-through mirror such as `oci-registry` can be an optional deployment
component. Kubernetes image volumes may suit pre-provisioned roots in the future,
but the portable runtime does not require containerd access or cluster features.

# Canopy CLI

Build a Dioxus browser plugin into a versioned `.canopy` ZIP archive.

## Install and run

Requires Rust, the `wasm32-unknown-unknown` target, and Dioxus CLI 0.7.x:

```sh
rustup target add wasm32-unknown-unknown
cargo install dioxus-cli --version 0.7.10 --locked
cargo install --path canopy-cli
```

From a plugin project:

```sh
canopy plugin build
```

From this workspace, build the existing example:

```sh
cargo run -p canopy-cli --bin canopy -- plugin build --manifest-path plugins/hello_world/Cargo.toml
```

Use `-p` (or `--package`) and `--bin` when package or binary selection is ambiguous.
`--output path/to/plugin.canopy` overrides the archive filename; relative output
paths are resolved from your working directory. The default is
`<cargo-target-directory>/<package-name>-<version>.canopy`.

## Package contract

Builds always use release mode and disable Dioxus full-stack mode. Name, version,
and optional description come from Cargo metadata, including inherited workspace
values. The generated archive contains a root `manifest.json`:

```json
{
  "schema": 1,
  "name": "hello_world",
  "version": "0.1.0",
  "runtime": "canopy-dioxus-web-v1",
  "entrypoint": {
    "module": "assets/hello_world-<hash>.js",
    "wasm": "assets/hello_world_bg-<hash>.wasm"
  }
}
```

Entrypoint names are resolved from Dioxus's build manifest. All generated public
files except root `index.html` are included, preserving assets, snippets, and
relative imports. Build tooling metadata and native executables are outside the
archive. Canopy supplies the HTML shell later; custom HTML contents, head tags,
and scripts are not transferred to that shell.

Dioxus embeds asset URLs in its generated JavaScript and Wasm. By default they
use `/plugins/<name>/<version>/files`. Use `--base-path /another/prefix` to build
for a different asset route; changing the route requires rebuilding. This
override takes precedence over the base path in `Dioxus.toml`.

The future host should create the Dioxus mount element (`<div id="main"></div>`),
install its runtime APIs, then import `entrypoint.module` from that asset route.
The generated release module starts the application automatically; the host
does not need to call its default initialization export again.

The selected Dioxus public output is cleared before each build to prevent stale
assets entering the archive. Cargo compilation caches remain available. Files
are stored in sorted order with fixed ZIP timestamps; identical input files
produce identical archives. The final archive is replaced only after packaging
succeeds. Symlinks, unsafe archive paths, and a user-supplied root `manifest.json`
are rejected.

`plugin new`, SDK scaffolding, server Wasm, uploads, and serving are deferred.
The existing server loader expects a different archive contract and will need
to be updated separately to load these browser-only packages.

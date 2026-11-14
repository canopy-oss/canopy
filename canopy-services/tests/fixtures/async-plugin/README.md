This library component verifies guest-visible async storage with the real Rust
bindings. Its `concurrent` export joins two storage reads; the test repository
holds both at a barrier so sequential execution would time out.

The RPC tests build it with `wasm32-unknown-unknown` and wrap it with
`wasm-tools component new`. Install that Rust target and `wasm-tools` before
running `cargo test -p canopy-services rpc::tests`. Dependencies must be cached
because the fixture build uses `--offline`.

Using a library on this target avoids the WASI CLI and I/O imports introduced by
a `wasm32-wasip2` binary build. The host deliberately registers only
storage, WASI clocks, and WASI randomness. Components importing additional WASI
interfaces fail to link.

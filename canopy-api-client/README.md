# Canopy HTTP client

Cargo generates the reqwest client and its Rust types from the workspace
`openapi.json` when building `canopy-client`. The generated source stays in
Cargo's build directory. Both native and WebAssembly builds use the same API.

```rust
use canopy_client::Client;

async fn check_health(origin: &str) -> Result<String, Box<dyn std::error::Error>> {
    let client = Client::new(origin)?;
    let health = client.health().await?.into_inner();

    Ok(health.status)
}
```

Pass an origin such as `http://localhost:3000` without a trailing slash.
The browser uses same-origin session cookies. Native callers can use
`Client::new_with_client` with a configured `reqwest::Client`.

## Changing the contract

1. Edit the route, DTOs and service conversions in `canopy-server/src/routes`.
2. Run `just openapi-generate` and review the changes to `openapi.json`.
3. Run `just openapi-check`, `cargo test -p canopy-server --lib` and
   `cargo check -p canopy-web --target wasm32-unknown-unknown`.
4. Commit the contract alongside the route and caller changes.

The server emits OpenAPI 3.1. The build script changes only the version
header to 3.0.3 in memory for Progenitor. Optional response fields are omitted
when absent. Each operation uses one JSON
error schema, `ErrorResponse`.

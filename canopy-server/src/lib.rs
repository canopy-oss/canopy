//! Canopy's API and plugin routes, composed into the Dioxus host server.
mod app;
mod config;
mod plugin;
mod routes;
mod state;

use std::path::PathBuf;
use tokio::sync::OnceCell;

// Dioxus may rebuild the router during a hot patch. Keep the cache lock and
// repository connection alive and reuse them instead of preparing a second root.
static STATE: OnceCell<state::AppState> = OnceCell::const_new();

/// Initialize backend resources once and build a router with the shared state.
/// CANOPY_CONFIG selects the configuration file (default: ./canopy.toml).
pub async fn router() -> anyhow::Result<axum::Router> {
    let state = STATE
        .get_or_try_init(|| async {
            let path = std::env::var_os("CANOPY_CONFIG")
                .map(PathBuf::from)
                .unwrap_or_else(|| "canopy.toml".into());
            let config = config::Config::load(&path)?;
            state::AppState::new(&config).await
        })
        .await?;
    Ok(app::router(state.clone()))
}

#[cfg(test)]
mod tests;

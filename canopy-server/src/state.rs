use std::sync::Arc;

use canopy_server_repositories::object_store::ObjectRepository;
use canopy_server_repositories::surreal_db::SurrealObjectRepository;
use wasmtime::{Config, Engine};

use crate::plugin::PluginRegistry;

/// Application state shared by all routes, built once in `main`.
#[derive(Clone)]
pub struct AppState {
    pub plugins: Arc<PluginRegistry>,
}

impl AppState {
    /// Connects the object repository and loads the plugin registry.
    pub async fn new() -> anyhow::Result<Self> {
        // Object repository (SurrealDB).
        let url = std::env::var("CANOPY_SURREAL_URL")
            .unwrap_or_else(|_| "ws://127.0.0.1:8000".to_string());
        let repository: Arc<dyn ObjectRepository + Send + Sync> = Arc::new(
            SurrealObjectRepository::connect_url(&url, "canopy", "canopy").await?,
        );
        tracing::info!("connected to object repository at {url}");

        // Plugin registry: one async-capable engine shared by every plugin.
        let mut config = Config::default();
        config.async_support(true);
        let engine = Engine::new(&config)?;
        let plugin_dir = std::env::var("CANOPY_PLUGINS_DIR")
            .unwrap_or_else(|_| "target/plugins".to_string());
        let plugins = Arc::new(PluginRegistry::load_dir(&engine, repository, std::path::Path::new(&plugin_dir))?);
        tracing::info!("loaded {} plugin(s) from {}", plugins.all().len(), plugin_dir);

        Ok(Self { plugins })
    }
}

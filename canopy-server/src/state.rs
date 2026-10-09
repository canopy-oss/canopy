use crate::{config::Config, plugin::Plugin};
use std::sync::Arc;

use canopy_server_repositories::object_store::ObjectRepository;
use canopy_server_repositories::surreal_db::SurrealObjectRepository;

/// Application state shared by all routes, built once in `main`.
#[derive(Clone)]
pub struct AppState {
    pub plugin: Arc<Plugin>,
    pub public_origin: Option<String>,
    pub _object_repository: Arc<dyn ObjectRepository + Send + Sync>,
}

impl AppState {
    /// Prepare the configured root and connect the object repository before readiness.
    pub async fn new(config: &Config) -> anyhow::Result<Self> {
        let plugin = Arc::new(crate::plugin::prepare(config).await?);
        // Object repository (SurrealDB).
        let url = std::env::var("CANOPY_SURREAL_URL")
            .unwrap_or_else(|_| "ws://127.0.0.1:8000".to_string());

        let object_repository: Arc<dyn ObjectRepository + Send + Sync> =
            Arc::new(SurrealObjectRepository::connect_url(&url, "canopy", "canopy").await?);

        tracing::info!("connected to object repository at {url}");

        Ok(Self {
            plugin,
            public_origin: config.public_origin.clone(),
            _object_repository: object_repository,
        })
    }
}

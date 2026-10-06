use std::sync::Arc;

use canopy_server_repositories::object_store::ObjectRepository;
use canopy_server_repositories::surreal_db::SurrealObjectRepository;

/// Application state shared by all routes, built once in `main`.
#[derive(Clone)]
pub struct AppState {
    pub _object_repository: Arc<dyn ObjectRepository + Send + Sync>,
}

impl AppState {
    /// Connects the object repository and loads the plugin registry.
    pub async fn new() -> anyhow::Result<Self> {
        // Object repository (SurrealDB).
        let url = std::env::var("CANOPY_SURREAL_URL")
            .unwrap_or_else(|_| "ws://127.0.0.1:8000".to_string());

        let object_repository: Arc<dyn ObjectRepository + Send + Sync> =
            Arc::new(SurrealObjectRepository::connect_url(&url, "canopy", "canopy").await?);

        tracing::info!("connected to object repository at {url}");

        Ok(Self {
            _object_repository: object_repository,
        })
    }
}

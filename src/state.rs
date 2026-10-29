use crate::config::Config;
use canopy_server_repositories::{
    plugin_cache::{CachedPluginRepository, PluginCacheConfig},
    surreal_db::{
        Config as SurrealConfig, MultiTenantSurrealClient, object_store::SurrealObjectRepository,
    },
};
use canopy_services::{plugin::PluginService, runtime::RuntimeService};
use std::{sync::Arc, time::Duration};

#[derive(Clone)]
pub struct AppState {
    pub plugins: Arc<PluginService>,
    pub runtime: Arc<RuntimeService>,
}

impl AppState {
    pub async fn new(config: &Config) -> anyhow::Result<Self> {
        let plugins = CachedPluginRepository::connect(&PluginCacheConfig {
            root_plugin: config.root_plugin.clone(),
            http_hosts: config.http_hosts(),
            directory: config.plugin_cache.directory.clone(),
            max_bytes: config.plugin_cache.max_bytes,
        })
        .await?;

        let url =
            std::env::var("CANOPY_SURREAL_URL").unwrap_or_else(|_| "ws://127.0.0.1:8000".into());

        let client = MultiTenantSurrealClient::connect(
            &url,
            SurrealConfig {
                max_capacity: 10,
                idle_time: Duration::from_secs(3600),
            },
        )
        .await?;

        let objects = SurrealObjectRepository::new(client);

        tracing::info!("connected to object repository at {url}");

        Ok(Self {
            plugins: Arc::new(PluginService::new(
                Box::new(plugins.clone()),
                config.public_origin.clone(),
            )),
            runtime: Arc::new(RuntimeService::new(Box::new(plugins), Box::new(objects))),
        })
    }
}

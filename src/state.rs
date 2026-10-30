use crate::config::Config;
use canopy_server_repositories::{
    plugin_cache::{CachedPluginRepository, PluginCacheConfig},
    surreal_db::{
        Config as SurrealConfig, SurrealClientPool, object_store::SurrealObjectRepository,
        pending_login::SurrealPendingLoginRepository, tenant::SurrealTenantRepository,
        user::SurrealUserRepository,
    },
};
use canopy_services::{auth::AuthService, plugin::PluginService, runtime::RuntimeService};
use std::{sync::Arc, time::Duration};

#[derive(Clone)]
pub struct AppState {
    pub auth: Arc<AuthService>,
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

        let client = SurrealClientPool::connect(
            &url,
            SurrealConfig {
                max_capacity: 10,
                idle_time: Duration::from_secs(3600),
            },
        )
        .await?;

        let auth = AuthService::new(
            Arc::new(SurrealUserRepository::new(client.clone())),
            Arc::new(SurrealTenantRepository::new(client.clone())),
            Arc::new(SurrealPendingLoginRepository::new(client.clone())),
        );
        let objects = SurrealObjectRepository::new(client);

        tracing::info!("connected to object repository at {url}");

        Ok(Self {
            auth: Arc::new(auth),
            plugins: Arc::new(PluginService::new(
                Box::new(plugins.clone()),
                config.public_origin.clone(),
            )),
            runtime: Arc::new(RuntimeService::new(Box::new(plugins), Box::new(objects))),
        })
    }
}

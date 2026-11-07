use crate::config::Config;
use canopy_server_repositories::{
    plugin_cache::{CachedPluginRepository, PluginCacheConfig},
    surreal_db::{
        Config as SurrealConfig, SurrealClientPool, object_store::SurrealObjectRepository,
        pending_login::SurrealPendingLoginRepository, tenant::SurrealTenantRepository,
        user::SurrealUserRepository,
    },
};
use canopy_services::{
    auth::{AuthService, SessionTokenIssuer, SessionTokenVerifier},
    plugin::PluginService,
    rpc::RpcService,
    runtime::RuntimeService,
    user::UserService,
};
use std::{sync::Arc, time::Duration};

#[derive(Clone)]
pub struct AppState {
    pub auth: Arc<AuthService>,
    pub sessions: Arc<SessionTokenVerifier>,
    pub users: Arc<UserService>,
    pub plugins: Arc<PluginService>,
    pub runtime: Arc<RuntimeService>,
    pub rpc: Arc<RpcService>,
}

impl AppState {
    pub async fn new(config: &Config) -> anyhow::Result<Self> {
        let private_key = tokio::fs::read(&config.session.private_key_file).await?;
        let public_key = tokio::fs::read(&config.session.public_key_file).await?;
        let session_tokens =
            SessionTokenIssuer::new(config.session.token_config(), &private_key, &public_key)?;
        let sessions = Arc::new(session_tokens.verifier());

        let plugins = CachedPluginRepository::connect(&PluginCacheConfig {
            root_plugin: config.root_plugin.clone(),
            http_hosts: config.http_hosts(),
            directory: config.plugin_cache.directory.clone(),
            max_bytes: config.plugin_cache.max_bytes,
        })
        .await?;

        let rpc = Arc::new(RpcService::new(&plugins).await?);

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

        let user_repository = Arc::new(SurrealUserRepository::new(client.clone()));
        let users = UserService::new(user_repository.clone());
        let mut auth = AuthService::new(
            user_repository,
            Arc::new(SurrealTenantRepository::new(client.clone())),
            Arc::new(SurrealPendingLoginRepository::new(client.clone())),
            Arc::new(session_tokens),
        );

        if config.allow_insecure_loopback_auth {
            auth = auth.with_insecure_loopback_for_development();
        }
        let objects = SurrealObjectRepository::new(client);

        tracing::info!("connected to object repository at {url}");

        Ok(Self {
            auth: Arc::new(auth),
            sessions,
            users: Arc::new(users),
            rpc,
            plugins: Arc::new(PluginService::new(
                Box::new(plugins.clone()),
                config.public_origin.clone(),
            )),
            runtime: Arc::new(RuntimeService::new(Box::new(plugins), Box::new(objects))),
        })
    }
}

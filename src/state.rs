use crate::{config::Config, routes::auth::cookies::AuthCookies};
use canopy_plugin_cache::{
    PluginCache, ReadThroughCache, storage::disk_lru::DiskBackedPluginStorage,
};
use canopy_plugin_registry::oci::{OciRegistry, OciRegistryPluginSource};
use canopy_server_event_bus::{InMemoryEventBusConfig, LocalEventBus};
use canopy_server_repositories::surreal_db::{
    Config as SurrealConfig, SurrealClientPool, object_store::SurrealObjectRepository,
    pending_login::SurrealPendingLoginRepository, plugin_instance::SurrealPluginInstanceRepository,
    tenant::SurrealTenantRepository, user::SurrealUserRepository,
};
use canopy_services::{
    auth::{AuthService, SessionTokenIssuer, SessionTokenVerifier},
    bootstrap::BootstrapService,
    events::{EventService, EventServiceConfig},
    health::HealthCheckService,
    plugin_assets::PluginAssetService,
    rpc::PluginService as PluginRpcService,
    user::UserService,
};
use oci_client::secrets::RegistryAuth;
use std::{sync::Arc, time::Duration};

#[derive(Clone)]
pub struct AppState {
    pub auth_cookies: AuthCookies,
    pub auth: Arc<AuthService>,
    pub sessions: Arc<SessionTokenVerifier>,
    pub users: Arc<UserService>,
    pub plugins: Arc<PluginAssetService>,
    pub events: Arc<EventService>,
    pub health_check: Arc<HealthCheckService>,
    pub bootstrap: Arc<BootstrapService>,
    pub rpc: Arc<PluginRpcService>,
    pub public_origin: Option<String>,
}

impl AppState {
    pub async fn new(config: &Config) -> anyhow::Result<Self> {
        let private_key = tokio::fs::read(&config.session.private_key_file).await?;
        let public_key = tokio::fs::read(&config.session.public_key_file).await?;
        let session_tokens =
            SessionTokenIssuer::new(config.session.token_config(), &private_key, &public_key)?;
        let sessions = Arc::new(session_tokens.verifier());

        let registries = config
            .registries
            .iter()
            .map(|registry| OciRegistry::new(&registry.host, RegistryAuth::Anonymous))
            .collect::<Result<Vec<_>, _>>()?;

        let write_registry = registries
            .first()
            .ok_or_else(|| anyhow::anyhow!("at least one plugin registry is required"))?;

        let write_registry = OciRegistry::new(write_registry.address(), RegistryAuth::Anonymous)?;

        let source = OciRegistryPluginSource::new(
            registries,
            write_registry,
            oci_client::Client::new(oci_client::client::ClientConfig {
                protocol: oci_client::client::ClientProtocol::HttpsExcept(config.http_hosts()),
                connect_timeout: Some(Duration::from_secs(10)),
                read_timeout: Some(Duration::from_secs(30)),
                platform_resolver: None,
                ..Default::default()
            }),
        );

        let plugins: Arc<dyn PluginCache> = Arc::new(ReadThroughCache::new(
            source,
            DiskBackedPluginStorage::new(config.plugin_cache.directory.clone()),
        ));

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
        let tenant_repository = Arc::new(SurrealTenantRepository::new(client.clone()));
        let plugin_instances = Arc::new(SurrealPluginInstanceRepository::new(client.clone()));

        let events_bus = Arc::new(LocalEventBus::new(InMemoryEventBusConfig::default()));

        let users = UserService::new(user_repository.clone());

        let mut auth = AuthService::new(
            user_repository.clone(),
            tenant_repository.clone(),
            Arc::new(SurrealPendingLoginRepository::new(client.clone())),
            Arc::new(session_tokens),
        );

        if config.allow_insecure_loopback_auth {
            auth = auth.with_insecure_loopback_for_development();
        }

        let objects = Arc::new(SurrealObjectRepository::new(client));

        let rpc = Arc::new(PluginRpcService::new(
            plugin_instances.clone(),
            plugins.clone(),
            objects,
            events_bus.clone(),
        )?);

        let bootstrap = Arc::new(BootstrapService::new(
            user_repository,
            tenant_repository,
            plugin_instances,
        ));

        tracing::info!("connected to object repository at {url}");

        Ok(Self {
            auth_cookies: AuthCookies::for_origin(
                config.public_origin.as_deref(),
                config.allow_insecure_loopback_auth,
            ),
            auth: Arc::new(auth),
            sessions,
            users: Arc::new(users),
            rpc,
            plugins: Arc::new(PluginAssetService::new(
                plugins,
                config.public_origin.clone(),
            )),
            events: Arc::new(EventService::new(events_bus, EventServiceConfig::default())),
            health_check: Arc::new(HealthCheckService),
            bootstrap,
            public_origin: config.public_origin.clone(),
        })
    }
}

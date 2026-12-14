use crate::{config::Config, routes::auth::cookies::AuthCookies};
use canopy_plugin_cache::{
    PluginCache, ReadThroughCache, storage::disk_lru::DiskBackedPluginStorage,
};
use canopy_plugin_registry::oci::{OciRegistry, OciRegistryPluginSource};
use canopy_server_event_bus::{InMemoryEventBusConfig, LocalEventBus};
use canopy_server_repositories_seaorm::{
    SeaOrmOAuthRepository, SeaOrmPendingLoginRepository, SeaOrmPluginRepository,
    SeaOrmTenantRepository, SeaOrmUserRepository,
};
use canopy_services::{
    authn::{AuthenticationService, SessionTokenIssuer, SessionTokenVerifier},
    authz::AuthorizationService,
    bootstrap::BootstrapService,
    events::{EventService, EventServiceConfig},
    health::HealthCheckService,
    oauth::{
        HttpClientMetadataResolver, OAuthAuthorizationService, OAuthConfig, OAuthResourceService,
    },
    plugin_assets::PluginAssetService,
    rpc::PluginService as PluginRpcService,
    tenant::TenantService,
    user::UserService,
};
use oci_client::secrets::RegistryAuth;
use std::{sync::Arc, time::Duration};

#[derive(Clone)]
pub struct AppState {
    pub auth_cookies: AuthCookies,
    pub auth: Arc<AuthenticationService>,
    pub oauth_authorization: Arc<OAuthAuthorizationService>,
    pub oauth_resource: Arc<OAuthResourceService>,
    pub sessions: Arc<SessionTokenVerifier>,
    pub users: Arc<UserService>,
    pub tenants: Arc<TenantService>,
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
            std::env::var("CANOPY_DATABASE_URL").unwrap_or_else(|_| config.database.url.clone());

        let db = canopy_server_repositories_seaorm::connect(&url).await?;

        if config.database.migrate_on_startup {
            canopy_server_repositories_seaorm::migrate(&db).await?;
        } else {
            canopy_server_repositories_seaorm::validate(&db).await?;
        }

        let user_repository = Arc::new(SeaOrmUserRepository::new(db.clone()));
        let tenant_repository = Arc::new(SeaOrmTenantRepository::new(db.clone()));
        let plugin_repository = Arc::new(SeaOrmPluginRepository::new(db.clone()));

        let events_bus = Arc::new(LocalEventBus::new(InMemoryEventBusConfig::default()));

        let users = UserService::new(user_repository.clone());

        let mut auth = AuthenticationService::new(
            user_repository.clone(),
            tenant_repository.clone(),
            Arc::new(SeaOrmPendingLoginRepository::new(db.clone())),
            Arc::new(session_tokens),
        );

        if config.allow_insecure_loopback_auth {
            auth = auth.with_insecure_loopback_for_development();
        }

        let oauth_origin = config
            .public_origin
            .clone()
            .unwrap_or_else(|| config.session.issuer.trim_end_matches('/').to_owned());

        let oauth_uri: axum::http::Uri = oauth_origin
            .parse()
            .map_err(|_| anyhow::anyhow!("invalid OAuth origin"))?;

        anyhow::ensure!(
            oauth_uri.path() == "/" && oauth_uri.query().is_none(),
            "OAuth origin must not contain a path or query"
        );

        let oauth_config = OAuthConfig::for_origin(&oauth_origin);
        let oauth_repository = Arc::new(SeaOrmOAuthRepository::new(db));
        let oauth_resolver = Arc::new(HttpClientMetadataResolver::new(
            config.allow_insecure_loopback_auth,
        )?);

        let oauth_authorization = Arc::new(OAuthAuthorizationService::new(
            oauth_config,
            oauth_repository.clone(),
            user_repository.clone(),
            tenant_repository.clone(),
            oauth_resolver,
        ));

        let oauth_resource = Arc::new(OAuthResourceService::new(
            oauth_origin,
            oauth_repository,
            user_repository.clone(),
            tenant_repository.clone(),
        ));

        let authorization = Arc::new(AuthorizationService::new(
            user_repository.clone(),
            tenant_repository.clone(),
            plugin_repository.clone(),
        ));

        let rpc = Arc::new(PluginRpcService::new(
            plugin_repository.clone(),
            authorization.clone(),
            plugins.clone(),
            events_bus.clone(),
        )?);

        let tenants = Arc::new(TenantService::new(
            tenant_repository.clone(),
            authorization.clone(),
        ));

        let bootstrap = Arc::new(BootstrapService::new(
            user_repository,
            tenant_repository,
            plugin_repository,
        ));

        tracing::info!("connected to database repositories");

        Ok(Self {
            auth_cookies: AuthCookies::for_origin(
                config.public_origin.as_deref(),
                config.allow_insecure_loopback_auth,
            ),
            auth: Arc::new(auth),
            oauth_authorization,
            oauth_resource,
            sessions,
            users: Arc::new(users),
            tenants,
            rpc,
            plugins: Arc::new(PluginAssetService::new(
                plugins,
                config.public_origin.clone(),
            )),
            events: Arc::new(EventService::new(
                authorization,
                events_bus,
                EventServiceConfig::default(),
            )),
            health_check: Arc::new(HealthCheckService),
            bootstrap,
            public_origin: config.public_origin.clone(),
        })
    }
}

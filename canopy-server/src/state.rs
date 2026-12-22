use crate::{
    acp_dispatcher::InMemoryAcpDispatcher, config::Config, routes::auth::cookies::AuthCookies,
};
use anyhow::Context;
use canopy_acp::AcpSdkClient;
use canopy_plugin_cache::{
    PluginCache, ReadThroughCache, storage::disk_lru::DiskBackedPluginStorage,
};
use canopy_plugin_registry::oci::{OciRegistry, OciRegistryPluginSource};
use canopy_server_event_bus::{
    EventBus, InMemoryEventBusConfig, LocalEventBus, RedisEventBus, RedisEventBusConfig,
};
use canopy_server_repositories_seaorm::{
    SeaOrmAcpSessionRepository, SeaOrmIdempotencyRepository, SeaOrmOAuthRepository,
    SeaOrmPendingLoginRepository, SeaOrmPendingOAuthAuthorizationRepository,
    SeaOrmPluginRepository, SeaOrmTenantRepository, SeaOrmUserRepository, SeaOrmWebhookRepository,
};
use canopy_services::{
    acp::{AcpDispatcher, AcpService, AcpServiceConfig, AgentTransportPolicy},
    authn::{
        AccountVerifier, AuthenticationService, BearerAuthService, SessionConfig, SessionService,
        oauth::{
            self, ApiScope, AuthorizationServer, HttpClientMetadataResolver, OAuthConfig,
            OAuthConsentService, OAuthResourceService, PublicOrigin, Storage,
        },
    },
    authz::AuthorizationService,
    bootstrap::BootstrapService,
    events::{EventService, EventServiceConfig},
    health::HealthCheckService,
    plugin_assets::PluginAssetService,
    rpc::PluginService as PluginRpcService,
    tenant::TenantService,
    token::{TokenFactory, TokenGenerator},
    user::UserService,
    utils::http::{CanopyHttpClient, HttpConfig},
    webhook::WebhookService,
};
use oci_client::secrets::RegistryAuth;
use std::{
    sync::Arc,
    time::{Duration, SystemTime},
};

#[derive(Clone)]
pub struct AppState {
    pub auth_cookies: AuthCookies,
    pub auth: Arc<AuthenticationService>,
    pub oauth_server: Arc<AuthorizationServer<SeaOrmOAuthRepository>>,
    pub oauth_consent: Arc<OAuthConsentService>,
    pub oauth_resource: Arc<OAuthResourceService>,
    pub bearer_auth: Arc<BearerAuthService>,
    pub sessions: Arc<SessionService>,
    pub users: Arc<UserService>,
    pub tenants: Arc<TenantService>,
    pub plugins: Arc<PluginAssetService>,
    pub events: Arc<EventService>,
    pub health_check: Arc<HealthCheckService>,
    pub bootstrap: Arc<BootstrapService>,
    pub rpc: Arc<PluginRpcService>,
    pub webhooks: Arc<WebhookService>,
    pub acp: Arc<AcpService>,
    pub public_origin: Option<PublicOrigin>,
}

impl AppState {
    pub async fn new(config: &Config) -> anyhow::Result<Self> {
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

        let url = std::env::var("CANOPY_SERVER_DATABASE_URL")
            .unwrap_or_else(|_| config.database.url.clone());

        let db = canopy_server_repositories_seaorm::connect(&url).await?;

        if config.database.migrate_on_startup {
            canopy_server_repositories_seaorm::migrate(&db).await?;
        } else {
            canopy_server_repositories_seaorm::validate(&db).await?;
        }

        let user_repository = Arc::new(SeaOrmUserRepository::new(db.clone()));
        let tenant_repository = Arc::new(SeaOrmTenantRepository::new(db.clone()));
        let plugin_repository = Arc::new(SeaOrmPluginRepository::new(db.clone()));
        let accounts = AccountVerifier::new(user_repository.clone(), tenant_repository.clone());

        let sessions = Arc::new(SessionService::new(
            Arc::new(canopy_server_repositories_seaorm::SeaOrmSessionRepository::new(db.clone())),
            accounts.clone(),
            SessionConfig {
                lifetime_seconds: config.session.lifetime_seconds,
            },
        )?);

        let events_bus: Arc<dyn EventBus> = match &config.event_bus {
            crate::config::EventBus::Local { channel_capacity } => {
                Arc::new(LocalEventBus::new(InMemoryEventBusConfig {
                    channel_capacity: channel_capacity.get(),
                }))
            }

            crate::config::EventBus::Redis {
                url,
                channel_prefix,
                channel_capacity,
            } => {
                let url = match std::env::var("CANOPY_SERVER_EVENT_BUS_REDIS_URL") {
                    Ok(value) => value
                        .parse()
                        .context("parse CANOPY_SERVER_EVENT_BUS_REDIS_URL")?,
                    Err(_) => url.clone(),
                };

                let bus = RedisEventBus::connect(RedisEventBusConfig {
                    url,
                    channel_prefix: channel_prefix.clone(),
                    channel_capacity: *channel_capacity,
                })
                .await
                .context("connect to redis event bus")?;

                tracing::info!("connected to redis event bus");

                Arc::new(bus)
            }
        };

        let tokens: Arc<dyn TokenFactory> = Arc::new(TokenGenerator::new());

        let users = Arc::new(UserService::new(
            user_repository.clone(),
            accounts.clone(),
            tokens.clone(),
        ));

        let mut auth = AuthenticationService::new(
            user_repository.clone(),
            tenant_repository.clone(),
            Arc::new(SeaOrmPendingLoginRepository::new(db.clone())),
            sessions.clone(),
        );

        if config.allow_insecure_loopback_auth {
            auth = auth.with_insecure_loopback_for_development();
        }

        let oauth_origin = match &config.public_origin {
            Some(origin) => origin.clone(),
            None => config
                .session
                .issuer
                .parse::<PublicOrigin>()
                .map_err(|error| anyhow::anyhow!("invalid OAuth origin: {error}"))?,
        };

        let mcp_resource = oauth_origin.join_path("/mcp");
        let api_resource = oauth_origin.join_path("/api");

        let oauth_config = OAuthConfig::builder(oauth_origin.as_str())
            .resource_scopes(&mcp_resource, ["mcp:access"])
            .resource_scopes(&api_resource, ApiScope::ALL)
            .supported_scope("mcp:access")
            .supported_scopes(ApiScope::ALL)
            .default_scope("mcp:access")
            .allow_insecure_loopback(config.allow_insecure_loopback_auth)
            .build();

        let oauth_repository = SeaOrmOAuthRepository::new(db.clone());
        let pending_oauth_repository =
            Arc::new(SeaOrmPendingOAuthAuthorizationRepository::new(db.clone()));

        let oauth_server = Arc::new(AuthorizationServer::new(
            oauth_config.to_server_config(),
            oauth_repository,
        ));

        for client in oauth::first_party_clients()? {
            oauth_server.register_client(client).await?;
        }

        if config.database.sweep_expired {
            use canopy_server_repositories::oauth::PendingOAuthAuthorizationRepository;

            let oauth_sweeper = oauth_server.clone();
            let session_sweeper = sessions.clone();
            let pending_oauth_sweeper = pending_oauth_repository.clone();

            tokio::spawn(async move {
                let mut interval = tokio::time::interval(Duration::from_secs(60));

                loop {
                    interval.tick().await;

                    if let Err(error) = oauth_sweeper.store().sweep_expired(SystemTime::now()).await
                    {
                        tracing::warn!(%error, "OAuth storage sweep failed");
                    }

                    if let Err(error) = session_sweeper.sweep_expired().await {
                        tracing::warn!(%error, "session sweep failed");
                    }

                    if let Err(error) = pending_oauth_sweeper
                        .delete_expired_pending_authorizations(chrono::Utc::now())
                        .await
                    {
                        tracing::warn!(%error, "pending OAuth authorization sweep failed");
                    }
                }
            });
        }

        let oauth_http_client = CanopyHttpClient::new(
            HttpConfig::builder()
                .allow_insecure_loopback(oauth_config.allow_insecure_loopback)
                .user_agent("Canopy-OAuth-Server/1.0")
                .build(),
        )?;

        let oauth_resolver = Arc::new(HttpClientMetadataResolver::new(oauth_http_client));

        let oauth_consent = Arc::new(OAuthConsentService::new(
            oauth_config.clone(),
            oauth_server.clone(),
            pending_oauth_repository,
            accounts.clone(),
            oauth_resolver,
        ));

        let mcp_protected_resource =
            oauth_config.protected_resource_config(&mcp_resource, Some(vec!["mcp:access".into()]));

        let api_protected_resource = oauth_config
            .protected_resource_config(&api_resource, Some(ApiScope::ALL.map(String::from).into()));

        let oauth_resource = Arc::new(
            OAuthResourceService::new(oauth_config, oauth_server.clone(), accounts.clone())
                .with_protected_resource(mcp_protected_resource)
                .with_protected_resource(api_protected_resource),
        );

        let bearer_auth = Arc::new(BearerAuthService::new(
            oauth_resource.clone(),
            user_repository.clone(),
            accounts.clone(),
            tokens.clone(),
        ));

        let authorization = Arc::new(AuthorizationService::new(
            user_repository.clone(),
            tenant_repository.clone(),
            plugin_repository.clone(),
        ));

        let acp_session_repository = Arc::new(SeaOrmAcpSessionRepository::new(db.clone()));

        let acp_client = Arc::new(AcpSdkClient::default());

        let agent_transport_policy = AgentTransportPolicy {
            allow_insecure_loopback: config.allow_insecure_loopback_auth,
            allow_stdio: config.agents.allow_stdio_transport,
        };

        let acp_config = AcpServiceConfig::builder(oauth_origin)
            .transport_policy(agent_transport_policy)
            .build();

        let acp_dispatcher: Arc<dyn AcpDispatcher> = Arc::new(InMemoryAcpDispatcher::spawn(
            acp_client.clone(),
            acp_session_repository.clone(),
        ));

        let acp = Arc::new(AcpService::new(
            acp_client,
            acp_dispatcher,
            acp_session_repository,
            user_repository.clone(),
            users.clone(),
            authorization.clone(),
            acp_config,
        ));

        let plugin_executor = Arc::new(canopy_plugin_executor_quickjs::QuickJsPluginExecutor::new(
            plugins.clone(),
            (&config.rpc).into(),
        ));

        let idempotency_repository = Arc::new(SeaOrmIdempotencyRepository::new(db.clone()));

        let rpc = Arc::new(PluginRpcService::new(
            plugin_repository.clone(),
            idempotency_repository,
            user_repository.clone(),
            authorization.clone(),
            events_bus.clone(),
            acp.clone(),
            plugin_executor,
            (&config.rpc).into(),
        ));

        let webhook_repository = Arc::new(SeaOrmWebhookRepository::new(db));

        let webhooks = Arc::new(WebhookService::new(
            webhook_repository,
            user_repository.clone(),
            authorization.clone(),
            rpc.clone(),
            Arc::new(accounts),
            tokens,
            config.public_origin.clone(),
        ));

        let tenants = Arc::new(TenantService::new(
            tenant_repository.clone(),
            user_repository.clone(),
            authorization.clone(),
            users.clone(),
        ));

        let bootstrap = Arc::new(BootstrapService::new(
            user_repository,
            tenant_repository,
            plugin_repository,
        ));

        tracing::info!("connected to database repositories");

        Ok(Self {
            auth_cookies: AuthCookies::for_origin(
                config.public_origin.as_ref().map(PublicOrigin::as_str),
                config.allow_insecure_loopback_auth,
            ),
            auth: Arc::new(auth),
            oauth_server,
            oauth_consent,
            oauth_resource,
            bearer_auth,
            sessions,
            users,
            tenants,
            rpc,
            webhooks,
            acp,
            plugins: Arc::new(PluginAssetService::new(plugins)),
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

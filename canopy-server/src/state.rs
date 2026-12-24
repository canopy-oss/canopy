use crate::{config::Config, routes::auth::cookies::AuthCookies};
use anyhow::Context;
use canopy_acp::AcpSdkClient;
use canopy_plugin_cache::{
    PluginCache, ReadThroughCache, storage::disk_lru::DiskBackedPluginStorage,
};
use canopy_plugin_registry::oci::{OciRegistry, OciRegistryPluginSource};
use canopy_server_event_bus::{
    EventBus, EventBusConfig, LiveObjectBus, LocalEventBus, LocalLiveObjectBus, RedisEventBus,
};
use canopy_server_repositories_seaorm::{
    SeaOrmAcpSessionRepository, SeaOrmIdempotencyRepository, SeaOrmLiveObjectRepository,
    SeaOrmOAuthRepository, SeaOrmPendingLoginRepository, SeaOrmPendingOAuthAuthorizationRepository,
    SeaOrmPluginRepository, SeaOrmTaskRepository, SeaOrmTenantRepository, SeaOrmUserRepository,
    SeaOrmWebhookRepository,
};
use canopy_services::{
    acp::{AcpService, AcpServiceConfig, AgentTransportPolicy},
    authn::{
        AccountVerifier, AuthenticationService, AuthenticationServiceConfig, BearerAuthService,
        MokaOidcProviderCache, OidcProviderCache, SessionService,
        oauth::{
            self, ApiScope, AuthorizationServer, HttpClientMetadataResolver, OAuthConfig,
            OAuthConsentService, OAuthResourceService, PublicOrigin,
        },
    },
    authz::AuthorizationService,
    bootstrap::BootstrapService,
    events::EventService,
    health::HealthCheckService,
    live::LiveObjectService,
    object_storage::ObjectStorage,
    plugin_assets::PluginAssetService,
    rpc::PluginService as PluginRpcService,
    tasks::{CanopyTasks, register_canopy_tasks},
    tenant::TenantService,
    token::{TokenFactory, TokenGenerator},
    user::{UserProfileStorage, UserService},
    utils::http::{CanopyHttpClient, HttpConfig},
    webhook::WebhookService,
};
use canopy_task_worker::WorkerRuntime;
use oci_client::secrets::RegistryAuth;
use std::{sync::Arc, time::Duration};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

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
    pub disable_plugin_asset_cache: bool,
    pub events: Arc<EventService>,
    pub live: Arc<LiveObjectService>,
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
            .map(|registry| OciRegistry::new(registry.host(), RegistryAuth::Anonymous))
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

        let db = canopy_server_repositories_seaorm::connect(&config.database.url).await?;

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
            config.session.clone(),
        )?);

        let (events_bus, live_bus): (Arc<dyn EventBus>, Arc<dyn LiveObjectBus>) =
            match &config.event_bus {
                EventBusConfig::Local(local) => (
                    Arc::new(LocalEventBus::new(local.clone())),
                    Arc::new(LocalLiveObjectBus::new(local.clone())),
                ),
                EventBusConfig::Redis(redis) => {
                    let bus = RedisEventBus::connect(redis.clone())
                        .await
                        .context("connect to redis event bus")?;

                    let live = bus.live_object_bus();

                    tracing::info!("connected to redis event bus");

                    (Arc::new(bus), Arc::new(live))
                }
            };

        let tokens: Arc<dyn TokenFactory> = Arc::new(TokenGenerator::new());

        let object_storage = config
            .object_storage
            .build()
            .context("initialize object storage")?;

        let profile_storage: Arc<dyn ObjectStorage> = Arc::new(UserProfileStorage::new(
            object_storage,
            config.user_profile_storage.clone(),
        ));

        let users = Arc::new(UserService::new(
            user_repository.clone(),
            accounts.clone(),
            tokens.clone(),
            profile_storage.clone(),
        ));

        let provider_cache: Arc<dyn OidcProviderCache> = Arc::new(MokaOidcProviderCache::new(
            config.oidc_provider_cache.clone(),
        ));

        let pending_login_repository = Arc::new(SeaOrmPendingLoginRepository::new(db.clone()));

        let auth = AuthenticationService::new(
            user_repository.clone(),
            tenant_repository.clone(),
            pending_login_repository.clone(),
            sessions.clone(),
            profile_storage,
            provider_cache,
            AuthenticationServiceConfig {
                allow_insecure_loopback: config.allow_insecure_loopback,
            },
        );

        let oauth_origin = config.public_origin.clone();

        let mcp_resource = oauth_origin.join_path("/mcp");
        let api_resource = oauth_origin.join_path("/api");

        let oauth_config = OAuthConfig::builder(oauth_origin.as_str())
            .resource_scopes(&mcp_resource, ["mcp:access"])
            .resource_scopes(&api_resource, ApiScope::ALL)
            .supported_scope("mcp:access")
            .supported_scopes(ApiScope::ALL)
            .default_scope("mcp:access")
            .allow_insecure_loopback(config.allow_insecure_loopback)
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
            pending_oauth_repository.clone(),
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
            allow_insecure_loopback: config.allow_insecure_loopback,
            allow_stdio: config.agents.allow_stdio,
        };

        let acp_config = AcpServiceConfig::builder(oauth_origin)
            .transport_policy(agent_transport_policy)
            .build();

        let acp = Arc::new(AcpService::new(
            acp_client,
            acp_session_repository,
            user_repository.clone(),
            users.clone(),
            authorization.clone(),
            acp_config,
        ));

        let plugin_executor = Arc::new(canopy_plugin_executor_quickjs::QuickJsPluginExecutor::new(
            plugins.clone(),
            config.plugin_executor.clone(),
        ));

        let idempotency_repository = Arc::new(SeaOrmIdempotencyRepository::new(db.clone()));
        let live_object_repository = Arc::new(SeaOrmLiveObjectRepository::new(db.clone()));
        let task_repository = Arc::new(SeaOrmTaskRepository::new(db.clone()));
        let task_wakeup = config.worker.enabled.then(|| Arc::new(Notify::new()));

        let live = Arc::new(LiveObjectService::new(
            live_object_repository.clone(),
            live_bus,
            authorization.clone(),
            Some(task_repository.clone()
                as Arc<dyn canopy_server_repositories::task::TaskRepository>),
            task_wakeup.clone(),
            config.live.clone(),
        ));

        let rpc = Arc::new(PluginRpcService::new(
            plugin_repository.clone(),
            idempotency_repository.clone(),
            user_repository.clone(),
            authorization.clone(),
            plugin_executor.clone(),
            plugin_executor,
            task_wakeup.clone(),
            config.rpc.clone(),
        ));

        if config.worker.enabled {
            register_canopy_tasks(
                WorkerRuntime::builder().with_task_queue(
                    task_repository.clone(),
                    config.worker.queue,
                    task_wakeup.clone(),
                ),
                CanopyTasks {
                    tasks: task_repository,
                    idempotency: idempotency_repository,
                    live: live.clone(),
                    events: events_bus.clone(),
                    acp: acp.clone(),
                    sessions: sessions.clone(),
                    oauth_store: Arc::new(SeaOrmOAuthRepository::new(db.clone())),
                    pending_oauth: pending_oauth_repository,
                    pending_logins: pending_login_repository,
                    wakeup: task_wakeup,
                    sweep_expired: config.database.sweep_expired,
                    sweeps: config.worker.sweeps.clone(),
                },
            )
            .build()
            .spawn(CancellationToken::new());
        }

        let webhook_repository = Arc::new(SeaOrmWebhookRepository::new(db));

        let webhooks = Arc::new(WebhookService::new(
            webhook_repository,
            user_repository.clone(),
            authorization.clone(),
            rpc.clone(),
            Arc::new(accounts),
            tokens,
            Some(config.public_origin.clone()),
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
                Some(config.public_origin.as_str()),
                config.allow_insecure_loopback,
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
            disable_plugin_asset_cache: config.allow_insecure_loopback,
            events: Arc::new(EventService::new(
                authorization,
                events_bus,
                config.events.clone(),
            )),
            live,
            health_check: Arc::new(HealthCheckService),
            bootstrap,
            public_origin: Some(config.public_origin.clone()),
        })
    }
}

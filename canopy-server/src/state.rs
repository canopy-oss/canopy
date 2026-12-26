use std::sync::Arc;

use anyhow::Context;
use canopy_acp::AcpSdkClient;
use canopy_server_event_bus::{
    EventBus, EventBusConfig, LiveObjectBus, LocalEventBus, LocalLiveObjectBus, RedisEventBus,
};
use canopy_server_repositories_seaorm::{
    SeaOrmAcpSessionRepository, SeaOrmIdempotencyRepository, SeaOrmLiveObjectRepository,
    SeaOrmOAuthRepository, SeaOrmPasskeyRepository, SeaOrmPendingLoginRepository,
    SeaOrmPendingOAuthAuthorizationRepository, SeaOrmPluginRepository, SeaOrmSessionRepository,
    SeaOrmTaskRepository, SeaOrmTenantRepository, SeaOrmUserRepository, SeaOrmWebhookRepository,
};
use canopy_services::{
    acp::{AcpService, AcpServiceConfig, AgentTransportPolicy},
    authn::{
        AccountVerifier, AuthenticationService, AuthenticationServiceConfig, BearerAuthService,
        IssuedPasskeySetupLink, MokaOidcProviderCache, MokaPasskeyChallengeStore,
        OidcProviderCache, PasskeyService, SessionService,
        oauth::{
            ApiScope, AuthorizationServer, HttpClientMetadataResolver, OAuthConfig,
            OAuthConsentService, OAuthResourceService, PublicOrigin,
        },
    },
    authz::AuthorizationService,
    bootstrap::{
        BootstrapOwnerIdentity, BootstrapService, BootstrapTenantStrategy, ServerBootstrapRequest,
        ServerBootstrapService,
    },
    events::EventService,
    health::HealthCheckService,
    live::LiveObjectService,
    object_storage::ObjectStorage,
    plugins::{
        DiskBackedPluginStorage, PluginDataCache, PluginDataService, ReadThroughPluginDataCache,
    },
    rpc::PluginService as PluginRpcService,
    tasks::{CanopyTasks, register_canopy_tasks},
    tenant::TenantService,
    token::{TokenFactory, TokenGenerator},
    user::{UserProfileStorage, UserService},
    utils::http::{CanopyHttpClient, HttpConfig},
    webhook::WebhookService,
};
use canopy_task_worker::WorkerRuntime;
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

use crate::{config::Config, routes::auth::cookies::AuthCookies};

#[derive(Clone)]
pub struct AppState {
    pub auth_cookies: AuthCookies,
    pub auth: Arc<AuthenticationService>,
    pub passkeys: Arc<PasskeyService>,
    pub oauth_server: Arc<AuthorizationServer<SeaOrmOAuthRepository>>,
    pub oauth_consent: Arc<OAuthConsentService>,
    pub oauth_resource: Arc<OAuthResourceService>,
    pub bearer_auth: Arc<BearerAuthService>,
    pub sessions: Arc<SessionService>,
    pub users: Arc<UserService>,
    pub tenants: Arc<TenantService>,
    pub plugins: Arc<PluginDataService>,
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

fn build_oauth_config(config: &Config) -> (OAuthConfig, String, String) {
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

    (oauth_config, mcp_resource, api_resource)
}

async fn connect_event_bus(
    config: &Config,
) -> anyhow::Result<(Arc<dyn EventBus>, Arc<dyn LiveObjectBus>)> {
    match &config.event_bus {
        EventBusConfig::Local(local) => Ok((
            Arc::new(LocalEventBus::new(local.clone())),
            Arc::new(LocalLiveObjectBus::new(local.clone())),
        )),
        EventBusConfig::Redis(redis) => {
            let bus = RedisEventBus::connect(redis.clone())
                .await
                .context("connect to redis event bus")?;

            let live = bus.live_object_bus();

            tracing::info!("connected to redis event bus");

            Ok((Arc::new(bus), Arc::new(live)))
        }
    }
}

fn resolve_os_owner_identity() -> BootstrapOwnerIdentity {
    let raw = std::env::var("USER")
        .or_else(|_| std::env::var("USERNAME"))
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "Owner".to_owned());

    let local_part: String = raw
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_'))
        .collect::<String>()
        .to_ascii_lowercase();

    let email_local = if local_part.is_empty() {
        "owner".to_owned()
    } else {
        local_part
    };

    BootstrapOwnerIdentity {
        display_name: raw,
        email: format!("{email_local}@localhost"),
    }
}

fn build_bootstrap_request(
    config: &Config,
    issue_setup_links: bool,
) -> anyhow::Result<ServerBootstrapRequest> {
    let exe_path = std::env::current_exe().ok();

    let default_plugin_archives = config
        .default_plugins
        .discover_archives(&config.data_dir, exe_path.as_deref())
        .context("discover default plugin archives")?;

    let tenants = if !config.tenants.is_empty() {
        let static_tenants = config
            .tenants
            .iter()
            .cloned()
            .map(|tenant| tenant.into_ensure_tenant(&config.public_origin, &config.default_plugins))
            .collect();

        BootstrapTenantStrategy::Static(static_tenants)
    } else if config.zeroconf_local {
        BootstrapTenantStrategy::ZeroConfLocal {
            root_plugin: config.default_plugins.root.clone(),
            root_config: config.default_plugins.root_config.clone(),
        }
    } else {
        BootstrapTenantStrategy::None
    };

    Ok(ServerBootstrapRequest {
        default_plugin_archives,
        tenants,
        owner_identity: resolve_os_owner_identity(),
        issue_setup_links,
    })
}

fn announce_passkey_setup_links(links: &[IssuedPasskeySetupLink]) {
    for link in links {
        println!();
        println!(
            "First-time passkey setup required for tenant `{}` ({}).",
            link.tenant_slug, link.display_name
        );
        println!("Open this one-time link in your browser to register a passkey:");
        println!("  {}", link.url);
        println!(
            "(You can generate a new link anytime with `canopy-server tenant setup {}`.)",
            link.tenant_slug
        );
        println!();
    }
}

/// Runs database migrations, OAuth client registration, default plugin sync, and static tenant setup.
pub async fn run_migrations(config: &Config) -> anyhow::Result<()> {
    let db = canopy_server_repositories_seaorm::connect(&config.database.url).await?;

    canopy_server_repositories_seaorm::migrate(&db).await?;

    let user_repository = Arc::new(SeaOrmUserRepository::new(db.clone()));
    let tenant_repository = Arc::new(SeaOrmTenantRepository::new(db.clone()));
    let plugin_repository = Arc::new(SeaOrmPluginRepository::new(db.clone()));
    let passkey_repository = Arc::new(SeaOrmPasskeyRepository::new(db.clone()));
    let accounts = AccountVerifier::new(user_repository.clone(), tenant_repository.clone());
    let tokens: Arc<dyn TokenFactory> = Arc::new(TokenGenerator::new());

    let sessions = Arc::new(SessionService::new(
        Arc::new(SeaOrmSessionRepository::new(db.clone())),
        accounts.clone(),
        config.session.clone(),
    )?);

    let object_storage = config
        .object_storage
        .build()
        .context("initialize object storage")?;

    let plugin_cache: Arc<dyn PluginDataCache> = Arc::new(ReadThroughPluginDataCache::new(
        object_storage.clone(),
        config.plugin_storage.prefix.clone(),
        DiskBackedPluginStorage::new(
            config.plugin_cache.directory.clone(),
            config.plugin_cache.max_bytes,
        ),
    ));

    let profile_storage: Arc<dyn ObjectStorage> = Arc::new(UserProfileStorage::new(
        object_storage.clone(),
        config.user_profile_storage.clone(),
    ));

    let users = Arc::new(UserService::new(
        user_repository.clone(),
        accounts,
        tokens,
        profile_storage,
    ));

    let authorization = Arc::new(AuthorizationService::new(
        user_repository.clone(),
        tenant_repository.clone(),
        plugin_repository.clone(),
    ));

    let tenants = Arc::new(TenantService::new(
        tenant_repository.clone(),
        user_repository.clone(),
        authorization.clone(),
        users,
    ));

    let (oauth_config, _, _) = build_oauth_config(config);

    let oauth_server = Arc::new(AuthorizationServer::new(
        oauth_config.to_server_config(),
        SeaOrmOAuthRepository::new(db),
    ));

    let plugin_executor = Arc::new(canopy_plugin_executor_quickjs::QuickJsPluginExecutor::new(
        plugin_cache.clone(),
        config.plugin_executor.clone(),
    ));

    let plugins = Arc::new(PluginDataService::new(
        plugin_repository,
        object_storage,
        plugin_cache,
        authorization,
        plugin_executor,
        config.plugin_storage.clone(),
    ));

    let passkeys = Arc::new(
        PasskeyService::new(
            config.public_origin.clone(),
            passkey_repository,
            tenant_repository.clone(),
            user_repository.clone(),
            sessions,
            Arc::new(MokaPasskeyChallengeStore::new()),
        )
        .context("initialize passkey service")?,
    );

    let server_bootstrap = ServerBootstrapService::new(
        oauth_server,
        tenant_repository,
        user_repository,
        plugins,
        tenants,
        passkeys,
    );

    let request = build_bootstrap_request(config, false)?;

    server_bootstrap.bootstrap(request).await?;

    tracing::info!("database migrations and default plugin bootstrap complete");

    Ok(())
}

/// Issues a fresh one-time passkey setup link for the specified (or default) passkey tenant.
pub async fn create_tenant_setup_link(
    config: &Config,
    tenant_slug: Option<&str>,
) -> anyhow::Result<IssuedPasskeySetupLink> {
    let db = canopy_server_repositories_seaorm::connect(&config.database.url).await?;

    canopy_server_repositories_seaorm::validate(&db).await?;

    let user_repository = Arc::new(SeaOrmUserRepository::new(db.clone()));
    let tenant_repository = Arc::new(SeaOrmTenantRepository::new(db.clone()));
    let passkey_repository = Arc::new(SeaOrmPasskeyRepository::new(db.clone()));
    let accounts = AccountVerifier::new(user_repository.clone(), tenant_repository.clone());

    let sessions = Arc::new(SessionService::new(
        Arc::new(SeaOrmSessionRepository::new(db)),
        accounts,
        config.session.clone(),
    )?);

    let passkeys = PasskeyService::new(
        config.public_origin.clone(),
        passkey_repository,
        tenant_repository,
        user_repository,
        sessions,
        Arc::new(MokaPasskeyChallengeStore::new()),
    )
    .context("initialize passkey service")?;

    let parsed_slug = tenant_slug
        .map(|raw| raw.parse::<canopy_services::tenant::TenantSlug>())
        .transpose()
        .context("invalid tenant slug")?;

    let link = passkeys
        .create_setup_link_for_tenant(parsed_slug.as_ref())
        .await
        .context("create passkey setup link")?;

    Ok(link)
}

#[allow(clippy::too_many_arguments)]
fn build_worker_runtime(
    config: &Config,
    task_repository: Arc<SeaOrmTaskRepository>,
    idempotency_repository: Arc<SeaOrmIdempotencyRepository>,
    live: Arc<LiveObjectService>,
    events_bus: Arc<dyn EventBus>,
    acp: Arc<AcpService>,
    sessions: Arc<SessionService>,
    oauth_store: Arc<SeaOrmOAuthRepository>,
    pending_oauth: Arc<SeaOrmPendingOAuthAuthorizationRepository>,
    pending_logins: Arc<SeaOrmPendingLoginRepository>,
    plugins: Arc<SeaOrmPluginRepository>,
    object_storage: Arc<dyn ObjectStorage>,
    wakeup: Option<Arc<Notify>>,
) -> WorkerRuntime {
    register_canopy_tasks(
        WorkerRuntime::builder().with_task_queue(
            task_repository.clone(),
            config.worker.queue,
            wakeup.clone(),
        ),
        CanopyTasks {
            tasks: task_repository,
            idempotency: idempotency_repository,
            live,
            events: events_bus,
            acp,
            sessions,
            oauth_store,
            pending_oauth,
            pending_logins,
            plugins,
            object_storage,
            plugin_storage_prefix: config.plugin_storage.prefix.clone(),
            wakeup,
            sweep_expired: config.database.sweep_expired,
            sweeps: config.worker.sweeps.clone(),
        },
    )
    .build()
}

/// Runs the standalone background task queue worker and periodic sweepers until `shutdown` fires.
pub async fn run_worker(config: &Config, shutdown: CancellationToken) -> anyhow::Result<()> {
    let db = canopy_server_repositories_seaorm::connect(&config.database.url).await?;

    canopy_server_repositories_seaorm::validate(&db).await?;

    let user_repository = Arc::new(SeaOrmUserRepository::new(db.clone()));
    let tenant_repository = Arc::new(SeaOrmTenantRepository::new(db.clone()));
    let plugin_repository = Arc::new(SeaOrmPluginRepository::new(db.clone()));
    let accounts = AccountVerifier::new(user_repository.clone(), tenant_repository.clone());
    let tokens: Arc<dyn TokenFactory> = Arc::new(TokenGenerator::new());

    let sessions = Arc::new(SessionService::new(
        Arc::new(SeaOrmSessionRepository::new(db.clone())),
        accounts.clone(),
        config.session.clone(),
    )?);

    let (events_bus, live_bus) = connect_event_bus(config).await?;

    let object_storage = config
        .object_storage
        .build()
        .context("initialize object storage")?;

    let profile_storage: Arc<dyn ObjectStorage> = Arc::new(UserProfileStorage::new(
        object_storage.clone(),
        config.user_profile_storage.clone(),
    ));

    let users = Arc::new(UserService::new(
        user_repository.clone(),
        accounts,
        tokens,
        profile_storage,
    ));

    let authorization = Arc::new(AuthorizationService::new(
        user_repository.clone(),
        tenant_repository,
        plugin_repository.clone(),
    ));

    let acp_session_repository = Arc::new(SeaOrmAcpSessionRepository::new(db.clone()));
    let acp_client = Arc::new(AcpSdkClient::default());

    let agent_transport_policy = AgentTransportPolicy {
        allow_insecure_loopback: config.allow_insecure_loopback,
        allow_stdio: config.agents.allow_stdio,
    };

    let acp_config = AcpServiceConfig::builder(config.public_origin.clone())
        .transport_policy(agent_transport_policy)
        .build();

    let acp = Arc::new(AcpService::new(
        acp_client,
        acp_session_repository,
        user_repository,
        users,
        authorization.clone(),
        acp_config,
    ));

    let idempotency_repository = Arc::new(SeaOrmIdempotencyRepository::new(db.clone()));
    let live_object_repository = Arc::new(SeaOrmLiveObjectRepository::new(db.clone()));
    let task_repository = Arc::new(SeaOrmTaskRepository::new(db.clone()));
    let pending_oauth = Arc::new(SeaOrmPendingOAuthAuthorizationRepository::new(db.clone()));
    let pending_logins = Arc::new(SeaOrmPendingLoginRepository::new(db.clone()));
    let wakeup = Arc::new(Notify::new());

    let live = Arc::new(LiveObjectService::new(
        live_object_repository,
        live_bus,
        authorization,
        Some(task_repository.clone() as Arc<dyn canopy_server_repositories::task::TaskRepository>),
        Some(wakeup.clone()),
        config.live.clone(),
    ));

    let runtime = build_worker_runtime(
        config,
        task_repository,
        idempotency_repository,
        live,
        events_bus,
        acp,
        sessions,
        Arc::new(SeaOrmOAuthRepository::new(db)),
        pending_oauth,
        pending_logins,
        plugin_repository,
        object_storage,
        Some(wakeup),
    );

    tracing::info!("worker runtime started");

    runtime.run(shutdown).await;

    tracing::info!("worker runtime stopped");

    Ok(())
}

impl AppState {
    pub async fn new_with_shutdown(
        config: &Config,
        shutdown: CancellationToken,
    ) -> anyhow::Result<Self> {
        let db = canopy_server_repositories_seaorm::connect(&config.database.url).await?;

        if config.database.migrate_on_startup {
            canopy_server_repositories_seaorm::migrate(&db).await?;
        } else {
            canopy_server_repositories_seaorm::validate(&db).await?;
        }

        let user_repository = Arc::new(SeaOrmUserRepository::new(db.clone()));
        let tenant_repository = Arc::new(SeaOrmTenantRepository::new(db.clone()));
        let plugin_repository = Arc::new(SeaOrmPluginRepository::new(db.clone()));
        let passkey_repository = Arc::new(SeaOrmPasskeyRepository::new(db.clone()));
        let accounts = AccountVerifier::new(user_repository.clone(), tenant_repository.clone());

        let sessions = Arc::new(SessionService::new(
            Arc::new(SeaOrmSessionRepository::new(db.clone())),
            accounts.clone(),
            config.session.clone(),
        )?);

        let (events_bus, live_bus) = connect_event_bus(config).await?;
        let tokens: Arc<dyn TokenFactory> = Arc::new(TokenGenerator::new());

        let object_storage = config
            .object_storage
            .build()
            .context("initialize object storage")?;

        let plugin_cache: Arc<dyn PluginDataCache> = Arc::new(ReadThroughPluginDataCache::new(
            object_storage.clone(),
            config.plugin_storage.prefix.clone(),
            DiskBackedPluginStorage::new(
                config.plugin_cache.directory.clone(),
                config.plugin_cache.max_bytes,
            ),
        ));

        let profile_storage: Arc<dyn ObjectStorage> = Arc::new(UserProfileStorage::new(
            object_storage.clone(),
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

        let passkeys = Arc::new(
            PasskeyService::new(
                config.public_origin.clone(),
                passkey_repository,
                tenant_repository.clone(),
                user_repository.clone(),
                sessions.clone(),
                Arc::new(MokaPasskeyChallengeStore::new()),
            )
            .context("initialize passkey service")?,
        );

        let auth = AuthenticationService::new(
            user_repository.clone(),
            tenant_repository.clone(),
            pending_login_repository.clone(),
            sessions.clone(),
            profile_storage,
            provider_cache,
            passkeys.clone(),
            AuthenticationServiceConfig {
                allow_insecure_loopback: config.allow_insecure_loopback,
            },
        );

        let (oauth_config, mcp_resource, api_resource) = build_oauth_config(config);
        let oauth_repository = SeaOrmOAuthRepository::new(db.clone());
        let pending_oauth_repository =
            Arc::new(SeaOrmPendingOAuthAuthorizationRepository::new(db.clone()));

        let oauth_server = Arc::new(AuthorizationServer::new(
            oauth_config.to_server_config(),
            oauth_repository,
        ));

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

        let tenants = Arc::new(TenantService::new(
            tenant_repository.clone(),
            user_repository.clone(),
            authorization.clone(),
            users.clone(),
        ));

        let acp_session_repository = Arc::new(SeaOrmAcpSessionRepository::new(db.clone()));
        let acp_client = Arc::new(AcpSdkClient::default());

        let agent_transport_policy = AgentTransportPolicy {
            allow_insecure_loopback: config.allow_insecure_loopback,
            allow_stdio: config.agents.allow_stdio,
        };

        let acp_config = AcpServiceConfig::builder(config.public_origin.clone())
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
            plugin_cache.clone(),
            config.plugin_executor.clone(),
        ));

        let plugins = Arc::new(PluginDataService::new(
            plugin_repository.clone(),
            object_storage.clone(),
            plugin_cache,
            authorization.clone(),
            plugin_executor.clone(),
            config.plugin_storage.clone(),
        ));

        if config.database.migrate_on_startup {
            let server_bootstrap = ServerBootstrapService::new(
                oauth_server.clone(),
                tenant_repository.clone(),
                user_repository.clone(),
                plugins.clone(),
                tenants.clone(),
                passkeys.clone(),
            );

            let request = build_bootstrap_request(config, true)?;
            let report = server_bootstrap.bootstrap(request).await?;

            announce_passkey_setup_links(&report.pending_passkey_setup_links);
        }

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
            build_worker_runtime(
                config,
                task_repository,
                idempotency_repository,
                live.clone(),
                events_bus.clone(),
                acp.clone(),
                sessions.clone(),
                Arc::new(SeaOrmOAuthRepository::new(db.clone())),
                pending_oauth_repository,
                pending_login_repository,
                plugin_repository.clone(),
                object_storage,
                task_wakeup,
            )
            .spawn(shutdown);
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
            passkeys,
            oauth_server,
            oauth_consent,
            oauth_resource,
            bearer_auth,
            sessions,
            users,
            tenants,
            plugins,
            rpc,
            webhooks,
            acp,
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

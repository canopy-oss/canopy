use std::{
    num::{NonZeroU64, NonZeroUsize},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use canopy_acp::AcpSdkClient;
use canopy_server_event_bus::{
    ChannelPrefix, EventBus, InMemoryEventBusConfig, LocalEventBus, RedisEventBus,
    RedisEventBusConfig, RedisUrl,
};
use canopy_server_repositories_seaorm::{
    SeaOrmAcpSessionRepository, SeaOrmIdempotencyRepository, SeaOrmOAuthRepository,
    SeaOrmPendingOAuthAuthorizationRepository, SeaOrmPluginRepository, SeaOrmSessionRepository,
    SeaOrmTaskRepository, SeaOrmTenantRepository, SeaOrmUserRepository,
};
use canopy_services::{
    acp::{AcpService, AcpServiceConfig, AgentTransportPolicy},
    authn::{AccountVerifier, SessionConfig, SessionService, oauth::PublicOrigin},
    authz::AuthorizationService,
    tasks::{CanopyTasks, WorkerSweeps, register_canopy_tasks},
    token::{TokenFactory, TokenGenerator},
    user::UserService,
};
use canopy_task_worker::{TaskWorkerConfig, WorkerRuntime};
use serde::Deserialize;
use tokio_util::sync::CancellationToken;

#[derive(Debug, Deserialize)]
struct StandaloneConfig {
    #[serde(default)]
    allow_insecure_loopback_auth: bool,
    #[serde(default)]
    database: DatabaseConfig,
    session: SessionFileConfig,
    public_origin: Option<PublicOrigin>,
    #[serde(default)]
    agents: AgentsConfig,
    #[serde(default)]
    event_bus: EventBusConfig,
    #[serde(default)]
    worker: WorkerFileConfig,
}

#[derive(Debug, Deserialize)]
#[serde(default)]
struct DatabaseConfig {
    url: String,
    sweep_expired: bool,
}

impl Default for DatabaseConfig {
    fn default() -> Self {
        Self {
            url: "sqlite://target/canopy.db".into(),
            sweep_expired: true,
        }
    }
}

#[derive(Debug, Deserialize)]
struct SessionFileConfig {
    issuer: String,
    lifetime_seconds: u32,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct AgentsConfig {
    allow_stdio_transport: bool,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "backend", rename_all = "snake_case")]
enum EventBusConfig {
    Local {
        #[serde(default = "default_event_bus_channel_capacity")]
        channel_capacity: NonZeroUsize,
    },
    Redis {
        url: RedisUrl,
        #[serde(default)]
        channel_prefix: ChannelPrefix,
        #[serde(default = "default_event_bus_channel_capacity")]
        channel_capacity: NonZeroUsize,
    },
}

fn default_event_bus_channel_capacity() -> NonZeroUsize {
    NonZeroUsize::new(InMemoryEventBusConfig::default().channel_capacity).unwrap()
}

impl Default for EventBusConfig {
    fn default() -> Self {
        Self::Local {
            channel_capacity: default_event_bus_channel_capacity(),
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(default)]
struct WorkerFileConfig {
    poll_interval_ms: NonZeroU64,
    concurrency: NonZeroUsize,
    lease_seconds: NonZeroU64,
    heartbeat_seconds: NonZeroU64,
    sweeps: WorkerSweeps,
}

impl Default for WorkerFileConfig {
    fn default() -> Self {
        let task = TaskWorkerConfig::default();

        Self {
            poll_interval_ms: NonZeroU64::new(task.poll_interval.as_millis() as u64).unwrap(),
            concurrency: NonZeroUsize::new(task.concurrency).unwrap(),
            lease_seconds: NonZeroU64::new(task.lease_duration.as_secs()).unwrap(),
            heartbeat_seconds: NonZeroU64::new(task.heartbeat_interval.as_secs()).unwrap(),
            sweeps: WorkerSweeps::default(),
        }
    }
}

impl From<&WorkerFileConfig> for TaskWorkerConfig {
    fn from(worker: &WorkerFileConfig) -> Self {
        Self {
            poll_interval: Duration::from_millis(worker.poll_interval_ms.get()),
            concurrency: worker.concurrency.get(),
            lease_duration: Duration::from_secs(worker.lease_seconds.get()),
            heartbeat_interval: Duration::from_secs(worker.heartbeat_seconds.get()),
            ..Self::default()
        }
    }
}

impl StandaloneConfig {
    fn load(path: &Path) -> Result<Self> {
        let path = path
            .canonicalize()
            .context("locate canopy.toml (set CANOPY_SERVER_CONFIG to select another file)")?;

        let mut config: Self =
            toml::from_str(&std::fs::read_to_string(&path)?).context("parse canopy.toml")?;

        ensure!(
            config.database.url.starts_with("sqlite:")
                || config.database.url.starts_with("postgresql://")
                || config.database.url.starts_with("postgres://"),
            "database.url must use a sqlite: or postgresql:// scheme"
        );

        if let Some(relative) = config.database.url.strip_prefix("sqlite://")
            && !relative.starts_with('/')
            && relative != ":memory:"
        {
            let resolved = path
                .parent()
                .context("configuration directory")?
                .join(relative);

            config.database.url = format!("sqlite://{}", resolved.display());
        }

        Ok(config)
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt::init();

    let config_path = std::env::var("CANOPY_SERVER_CONFIG")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("canopy.toml"));

    let config = StandaloneConfig::load(&config_path)?;

    let url =
        std::env::var("CANOPY_SERVER_DATABASE_URL").unwrap_or_else(|_| config.database.url.clone());

    let db = canopy_server_repositories_seaorm::connect(&url).await?;

    canopy_server_repositories_seaorm::validate(&db).await?;

    let events: Arc<dyn EventBus> = match &config.event_bus {
        EventBusConfig::Local { channel_capacity } => {
            Arc::new(LocalEventBus::new(InMemoryEventBusConfig {
                channel_capacity: channel_capacity.get(),
            }))
        }
        EventBusConfig::Redis {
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

    let user_repository = Arc::new(SeaOrmUserRepository::new(db.clone()));
    let tenant_repository = Arc::new(SeaOrmTenantRepository::new(db.clone()));
    let plugin_repository = Arc::new(SeaOrmPluginRepository::new(db.clone()));
    let task_repository = Arc::new(SeaOrmTaskRepository::new(db.clone()));
    let idempotency_repository = Arc::new(SeaOrmIdempotencyRepository::new(db.clone()));
    let acp_session_repository = Arc::new(SeaOrmAcpSessionRepository::new(db.clone()));
    let oauth_store = Arc::new(SeaOrmOAuthRepository::new(db.clone()));

    let pending_oauth = Arc::new(SeaOrmPendingOAuthAuthorizationRepository::new(db.clone()));

    let accounts = AccountVerifier::new(user_repository.clone(), tenant_repository.clone());
    let tokens: Arc<dyn TokenFactory> = Arc::new(TokenGenerator::new());

    let sessions = Arc::new(SessionService::new(
        Arc::new(SeaOrmSessionRepository::new(db)),
        accounts.clone(),
        SessionConfig {
            lifetime_seconds: config.session.lifetime_seconds,
        },
    )?);

    let users = Arc::new(UserService::new(user_repository.clone(), accounts, tokens));

    let authorization = Arc::new(AuthorizationService::new(
        user_repository.clone(),
        tenant_repository,
        plugin_repository,
    ));

    let oauth_origin = match &config.public_origin {
        Some(origin) => origin.clone(),
        None => config
            .session
            .issuer
            .parse::<PublicOrigin>()
            .map_err(|error| anyhow::anyhow!("invalid OAuth origin: {error}"))?,
    };

    let acp_config = AcpServiceConfig::builder(oauth_origin)
        .transport_policy(AgentTransportPolicy {
            allow_insecure_loopback: config.allow_insecure_loopback_auth,
            allow_stdio: config.agents.allow_stdio_transport,
        })
        .build();

    let acp = Arc::new(AcpService::new(
        Arc::new(AcpSdkClient::default()),
        acp_session_repository,
        user_repository,
        users,
        authorization,
        acp_config,
    ));

    let runtime = register_canopy_tasks(
        WorkerRuntime::builder().with_task_queue(
            task_repository.clone(),
            (&config.worker).into(),
            None,
        ),
        CanopyTasks {
            tasks: task_repository,
            idempotency: idempotency_repository,
            events,
            acp,
            sessions,
            oauth_store,
            pending_oauth,
            wakeup: None,
            sweep_expired: config.database.sweep_expired,
            sweeps: config.worker.sweeps,
        },
    )
    .build();

    let shutdown = CancellationToken::new();
    let shutdown_signal = shutdown.clone();

    tokio::spawn(async move {
        let _ = tokio::signal::ctrl_c().await;

        tracing::info!("received shutdown signal, draining worker runtime");

        shutdown_signal.cancel();
    });

    tracing::info!("canopy-task-worker started");

    runtime.run(shutdown).await;

    tracing::info!("canopy-task-worker stopped");

    Ok(())
}

use std::{
    collections::HashMap,
    io::{self, IsTerminal},
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::{Context, Result, ensure};
use canopy_acp::AcpSdkClient;
use canopy_server_event_bus::{
    EventBus, EventBusConfig, LiveObjectBus, LocalEventBus, LocalLiveObjectBus, RedisEventBus,
};
use canopy_server_repositories_seaorm::{
    SeaOrmAcpSessionRepository, SeaOrmIdempotencyRepository, SeaOrmLiveObjectRepository,
    SeaOrmOAuthRepository, SeaOrmPendingLoginRepository, SeaOrmPendingOAuthAuthorizationRepository,
    SeaOrmPluginRepository, SeaOrmSessionRepository, SeaOrmTaskRepository, SeaOrmTenantRepository,
    SeaOrmUserRepository,
};
use canopy_services::{
    acp::{AcpService, AcpServiceConfig, AgentTransportPolicy},
    authn::{AccountVerifier, SessionConfig, SessionService, oauth::PublicOrigin},
    authz::AuthorizationService,
    live::{LiveObjectService, LiveObjectServiceConfig},
    object_storage::{ObjectStorage, ObjectStorageConfig},
    plugins::PluginStorageConfig,
    tasks::{CanopyTasks, WorkerSweeps, register_canopy_tasks},
    token::{TokenFactory, TokenGenerator},
    user::{UserProfileStorage, UserProfileStorageConfig, UserService},
};
use canopy_task_worker::{TaskWorkerConfig, WorkerRuntime};
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;
use tracing::Instrument;
use tracing_subscriber::{
    EnvFilter, fmt as tracing_fmt, layer::SubscriberExt, util::SubscriberInitExt,
};

const DEFAULT_LOG_FILTER: &str = "info,sqlx=warn";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum LogFormat {
    #[default]
    Json,
    Pretty,
}

const SERVER_DATA_SUBDIR: &str = "canopy/server";
const CONFIG_FILE_NAME: &str = "canopy.toml";
const ENV_PREFIX: &str = "CANOPY_SERVER";
const ENV_CONFIG_PATH: &str = "CANOPY_SERVER_CONFIG";
const ENV_DATA_DIR: &str = "CANOPY_SERVER_DATA_DIR";
const DEFAULT_PUBLIC_ORIGIN: PublicOrigin = PublicOrigin::new_unchecked("https://localhost:3000");
const DEFAULT_DATABASE_URL: &str = "sqlite://canopy.db";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct StandaloneConfig {
    log_format: LogFormat,
    allow_insecure_loopback: bool,
    public_origin: PublicOrigin,
    database: DatabaseConfig,
    session: SessionConfig,
    agents: AgentsConfig,
    live: LiveObjectServiceConfig,
    event_bus: EventBusConfig,
    object_storage: ObjectStorageConfig,
    plugin_storage: PluginStorageConfig,
    user_profile_storage: UserProfileStorageConfig,
    worker: WorkerSection,
}

impl Default for StandaloneConfig {
    fn default() -> Self {
        Self {
            log_format: LogFormat::default(),
            allow_insecure_loopback: false,
            public_origin: DEFAULT_PUBLIC_ORIGIN,
            database: DatabaseConfig::default(),
            session: SessionConfig::default(),
            agents: AgentsConfig::default(),
            live: LiveObjectServiceConfig::default(),
            event_bus: EventBusConfig::default(),
            object_storage: ObjectStorageConfig::default(),
            plugin_storage: PluginStorageConfig::default(),
            user_profile_storage: UserProfileStorageConfig::default(),
            worker: WorkerSection::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct DatabaseConfig {
    url: String,
    sweep_expired: bool,
}

impl Default for DatabaseConfig {
    fn default() -> Self {
        Self {
            url: DEFAULT_DATABASE_URL.to_owned(),
            sweep_expired: true,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct AgentsConfig {
    allow_stdio: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
struct WorkerSection {
    queue: TaskWorkerConfig,
    sweeps: WorkerSweeps,
}

impl StandaloneConfig {
    fn load() -> Result<Self> {
        let env: HashMap<String, String> = std::env::vars().collect();

        Self::load_from_sources(&env, dirs::data_local_dir())
    }

    fn load_from_sources(
        env: &HashMap<String, String>,
        os_data_dir: Option<PathBuf>,
    ) -> Result<Self> {
        let data_dir = env_path(env, ENV_DATA_DIR)
            .or_else(|| os_data_dir.map(|dir| dir.join(SERVER_DATA_SUBDIR)))
            .context("resolve Canopy server data directory (set CANOPY_SERVER_DATA_DIR)")?;

        let explicit_config = env_path(env, ENV_CONFIG_PATH);

        let (config_path, required) = match explicit_config {
            Some(path) => (path, true),
            None => (data_dir.join(CONFIG_FILE_NAME), false),
        };

        let filtered_env: HashMap<String, String> = env
            .iter()
            .filter(|(key, _)| key.as_str() != ENV_CONFIG_PATH && key.as_str() != ENV_DATA_DIR)
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();

        let loaded = config::Config::builder()
            .add_source(
                config::File::from(config_path.as_path())
                    .format(config::FileFormat::Toml)
                    .required(required),
            )
            .add_source(
                config::Environment::with_prefix(ENV_PREFIX)
                    .prefix_separator("_")
                    .separator("__")
                    .try_parsing(true)
                    .source(Some(filtered_env)),
            )
            .build()
            .with_context(|| format!("load configuration from {}", config_path.display()))?;

        let mut config: Self = loaded
            .try_deserialize()
            .with_context(|| format!("parse configuration from {}", config_path.display()))?;

        config.resolve_and_validate(&data_dir)?;

        Ok(config)
    }

    fn resolve_and_validate(&mut self, data_dir: &Path) -> Result<()> {
        if self.allow_insecure_loopback {
            ensure!(
                self.public_origin.is_loopback(),
                "allow_insecure_loopback is restricted to loopback public_origin values"
            );
        } else {
            ensure!(
                self.public_origin.is_https(),
                "public_origin must use https unless allow_insecure_loopback is enabled"
            );
        }

        ensure!(
            self.session.lifetime_seconds > 0,
            "session.lifetime_seconds must be positive"
        );
        ensure!(
            self.database.url.starts_with("sqlite:")
                || self.database.url.starts_with("postgresql://")
                || self.database.url.starts_with("postgres://"),
            "database.url must use a sqlite: or postgresql:// scheme"
        );

        if let Some(relative) = self.database.url.strip_prefix("sqlite://")
            && !relative.starts_with('/')
            && relative != ":memory:"
        {
            let resolved = data_dir.join(relative);

            self.database.url = format!("sqlite://{}", resolved.display());
        }

        self.object_storage.resolve_relative_to(data_dir);

        Ok(())
    }
}

fn env_path(env: &HashMap<String, String>, key: &str) -> Option<PathBuf> {
    env.get(key)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

fn init_tracing(format: LogFormat) -> Result<()> {
    let rust_log = match std::env::var("RUST_LOG") {
        Ok(value) => Some(value),
        Err(std::env::VarError::NotPresent) => None,
        Err(error) => return Err(error).context("read RUST_LOG"),
    };

    let filter = match rust_log.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
        Some(directives) => EnvFilter::try_new(directives)
            .with_context(|| format!("parse RUST_LOG filter `{directives}`"))?,
        None => EnvFilter::new(DEFAULT_LOG_FILTER),
    };

    match format {
        LogFormat::Json => {
            tracing_subscriber::registry()
                .with(filter)
                .with(tracing_fmt::layer().json())
                .try_init()
                .map_err(|error| anyhow::anyhow!("{error}"))?;
        }
        LogFormat::Pretty => {
            let ansi = io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none();

            tracing_subscriber::registry()
                .with(filter)
                .with(
                    tracing_fmt::layer()
                        .with_ansi(ansi)
                        .pretty()
                        .with_file(false)
                        .with_line_number(false),
                )
                .try_init()
                .map_err(|error| anyhow::anyhow!("{error}"))?;
        }
    }

    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    let config = StandaloneConfig::load()?;

    init_tracing(config.log_format)?;

    let db = canopy_server_repositories_seaorm::connect(&config.database.url).await?;

    canopy_server_repositories_seaorm::validate(&db).await?;

    let (events, live_bus): (Arc<dyn EventBus>, Arc<dyn LiveObjectBus>) = match &config.event_bus {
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

    let user_repository = Arc::new(SeaOrmUserRepository::new(db.clone()));
    let tenant_repository = Arc::new(SeaOrmTenantRepository::new(db.clone()));
    let plugin_repository = Arc::new(SeaOrmPluginRepository::new(db.clone()));
    let task_repository = Arc::new(SeaOrmTaskRepository::new(db.clone()));
    let idempotency_repository = Arc::new(SeaOrmIdempotencyRepository::new(db.clone()));
    let acp_session_repository = Arc::new(SeaOrmAcpSessionRepository::new(db.clone()));
    let live_object_repository = Arc::new(SeaOrmLiveObjectRepository::new(db.clone()));
    let oauth_store = Arc::new(SeaOrmOAuthRepository::new(db.clone()));

    let pending_oauth = Arc::new(SeaOrmPendingOAuthAuthorizationRepository::new(db.clone()));
    let pending_logins = Arc::new(SeaOrmPendingLoginRepository::new(db.clone()));

    let accounts = AccountVerifier::new(user_repository.clone(), tenant_repository.clone());
    let tokens: Arc<dyn TokenFactory> = Arc::new(TokenGenerator::new());

    let sessions = Arc::new(SessionService::new(
        Arc::new(SeaOrmSessionRepository::new(db)),
        accounts.clone(),
        config.session.clone(),
    )?);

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

    let acp_config = AcpServiceConfig::builder(config.public_origin)
        .transport_policy(AgentTransportPolicy {
            allow_insecure_loopback: config.allow_insecure_loopback,
            allow_stdio: config.agents.allow_stdio,
        })
        .build();

    let acp = Arc::new(AcpService::new(
        Arc::new(AcpSdkClient::default()),
        acp_session_repository,
        user_repository,
        users,
        authorization.clone(),
        acp_config,
    ));

    let live = Arc::new(LiveObjectService::new(
        live_object_repository,
        live_bus,
        authorization,
        Some(task_repository.clone()),
        None,
        config.live,
    ));

    let runtime = register_canopy_tasks(
        WorkerRuntime::builder().with_task_queue(
            task_repository.clone(),
            config.worker.queue,
            None,
        ),
        CanopyTasks {
            tasks: task_repository,
            idempotency: idempotency_repository,
            live,
            events,
            acp,
            sessions,
            oauth_store,
            pending_oauth,
            pending_logins,
            plugins: plugin_repository,
            object_storage,
            plugin_storage_prefix: config.plugin_storage.prefix,
            wakeup: None,
            sweep_expired: config.database.sweep_expired,
            sweeps: config.worker.sweeps,
        },
    )
    .build();

    let shutdown = CancellationToken::new();
    let shutdown_signal = shutdown.clone();

    tokio::spawn(
        async move {
            let _ = tokio::signal::ctrl_c().await;

            tracing::info!("received shutdown signal, draining worker runtime");

            shutdown_signal.cancel();
        }
        .instrument(tracing::info_span!(parent: None, "shutdown_listener")),
    );

    tracing::info!("canopy-task-worker started");

    runtime.run(shutdown).await;

    tracing::info!("canopy-task-worker stopped");

    Ok(())
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn loads_zeroconf_defaults_and_ignores_server_only_fields_in_shared_toml() {
        let data_dir = tempfile::tempdir().unwrap();

        let defaults = StandaloneConfig::load_from_sources(
            &HashMap::from([(
                ENV_DATA_DIR.to_owned(),
                data_dir.path().display().to_string(),
            )]),
            None,
        )
        .unwrap();

        assert_eq!(
            defaults.database.url,
            format!("sqlite://{}", data_dir.path().join("canopy.db").display())
        );

        assert_eq!(
            defaults.object_storage,
            ObjectStorageConfig::Disk {
                directory: data_dir.path().join("files"),
            }
        );

        std::fs::write(
            data_dir.path().join(CONFIG_FILE_NAME),
            r#"
listen = "0.0.0.0:3000"
allow_insecure_loopback = false

[worker.queue]
concurrency = 6
poll_interval = "250ms"

[worker.sweeps.sessions]
interval = "2m"
"#,
        )
        .unwrap();

        let shared = StandaloneConfig::load_from_sources(
            &HashMap::from([(
                ENV_DATA_DIR.to_owned(),
                data_dir.path().display().to_string(),
            )]),
            None,
        )
        .unwrap();

        assert_eq!(shared.worker.queue.concurrency, 6);
        assert_eq!(
            shared.worker.queue.poll_interval,
            Duration::from_millis(250)
        );
        assert_eq!(
            shared.worker.sweeps.sessions.interval,
            Duration::from_secs(120)
        );
    }
}

use std::{
    collections::{BTreeSet, HashMap},
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use canopy_plugin_executor_quickjs::QuickJsExecutorConfig;
use canopy_server_event_bus::EventBusConfig;
use canopy_services::{
    authn::{MokaOidcProviderCacheConfig, SessionConfig, oauth::PublicOrigin},
    events::EventServiceConfig,
    live::LiveObjectServiceConfig,
    object_storage::ObjectStorageConfig,
    rpc::PluginServiceConfig,
    tasks::WorkerSweeps,
    user::UserProfileStorageConfig,
};
use canopy_task_worker::TaskWorkerConfig;
use serde::{Deserialize, Serialize};

mod registry;

pub use registry::Registry;

const SERVER_DATA_SUBDIR: &str = "canopy/server";
const CONFIG_FILE_NAME: &str = "canopy.toml";
const ENV_PREFIX: &str = "CANOPY_SERVER";
const ENV_CONFIG_PATH: &str = "CANOPY_SERVER_CONFIG";
const ENV_DATA_DIR: &str = "CANOPY_SERVER_DATA_DIR";
const DEFAULT_LISTEN: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 3000);
const DEFAULT_PUBLIC_ORIGIN: PublicOrigin = PublicOrigin::new_unchecked("https://localhost:3000");
const DEFAULT_DATABASE_URL: &str = "sqlite://canopy.db";
const DEFAULT_PLUGIN_CACHE_DIR: &str = "plugin-cache";
const DEFAULT_REGISTRY: Registry = Registry::new_unchecked("ghcr.io", false);

/// Top-level Canopy server configuration loaded from defaults, `canopy.toml`, and `CANOPY_SERVER_*` env vars.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub listen: SocketAddr,
    pub allow_insecure_loopback: bool,
    pub public_origin: PublicOrigin,
    pub oidc_provider_cache: MokaOidcProviderCacheConfig,
    pub session: SessionConfig,
    pub database: Database,
    pub registries: Vec<Registry>,
    pub plugin_cache: Cache,
    pub object_storage: ObjectStorageConfig,
    pub user_profile_storage: UserProfileStorageConfig,
    pub rpc: PluginServiceConfig,
    pub plugin_executor: QuickJsExecutorConfig,
    pub agents: Agents,
    pub events: EventServiceConfig,
    pub live: LiveObjectServiceConfig,
    pub event_bus: EventBusConfig,
    pub worker: Worker,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            listen: DEFAULT_LISTEN,
            allow_insecure_loopback: false,
            public_origin: DEFAULT_PUBLIC_ORIGIN,
            oidc_provider_cache: MokaOidcProviderCacheConfig::default(),
            session: SessionConfig::default(),
            database: Database::default(),
            registries: vec![DEFAULT_REGISTRY],
            plugin_cache: Cache::default(),
            object_storage: ObjectStorageConfig::default(),
            user_profile_storage: UserProfileStorageConfig::default(),
            rpc: PluginServiceConfig::default(),
            plugin_executor: QuickJsExecutorConfig::default(),
            agents: Agents::default(),
            events: EventServiceConfig::default(),
            live: LiveObjectServiceConfig::default(),
            event_bus: EventBusConfig::default(),
            worker: Worker::default(),
        }
    }
}

/// Database connection and startup lifecycle settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Database {
    pub url: String,
    pub migrate_on_startup: bool,
    pub sweep_expired: bool,
}

impl Default for Database {
    fn default() -> Self {
        Self {
            url: DEFAULT_DATABASE_URL.to_owned(),
            migrate_on_startup: true,
            sweep_expired: true,
        }
    }
}

/// Disk-backed plugin cache settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Cache {
    pub directory: PathBuf,
}

impl Default for Cache {
    fn default() -> Self {
        Self {
            directory: PathBuf::from(DEFAULT_PLUGIN_CACHE_DIR),
        }
    }
}

/// Agent transport policy toggles for the server.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Agents {
    pub allow_stdio: bool,
}

/// In-process background worker settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Worker {
    pub enabled: bool,
    pub queue: TaskWorkerConfig,
    pub sweeps: WorkerSweeps,
}

impl Default for Worker {
    fn default() -> Self {
        Self {
            enabled: true,
            queue: TaskWorkerConfig::default(),
            sweeps: WorkerSweeps::default(),
        }
    }
}

impl Config {
    /// Loads server configuration from defaults, optional `<data_dir>/canopy.toml`, and `CANOPY_SERVER_*` env vars.
    pub fn load() -> Result<Self> {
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
                    .list_separator(",")
                    .with_list_parse_key("registries")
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
            !self.registries.is_empty(),
            "at least one plugin registry is required"
        );

        let mut hosts = BTreeSet::new();

        for registry in &self.registries {
            ensure!(hosts.insert(registry.host()), "duplicate registry host");
        }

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

        if self.plugin_cache.directory.is_relative() {
            self.plugin_cache.directory = data_dir.join(&self.plugin_cache.directory);
        }

        self.object_storage.resolve_relative_to(data_dir);

        Ok(())
    }

    pub fn http_hosts(&self) -> Vec<String> {
        self.registries
            .iter()
            .filter(|registry| registry.plain_http())
            .map(|registry| registry.host().to_owned())
            .collect()
    }
}

fn env_path(env: &HashMap<String, String>, key: &str) -> Option<PathBuf> {
    env.get(key)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use std::{num::NonZeroUsize, time::Duration};

    use canopy_server_event_bus::{ChannelPrefix, InMemoryEventBusConfig, RedisEventBusConfig};

    use super::*;

    fn load_with(data_dir: &Path, env: &[(&str, &str)]) -> Result<Config> {
        let mut map: HashMap<String, String> = env
            .iter()
            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
            .collect();

        map.entry(ENV_DATA_DIR.to_owned())
            .or_insert_with(|| data_dir.display().to_string());

        Config::load_from_sources(&map, None)
    }

    #[test]
    fn loads_zeroconf_defaults_without_creating_a_config_file() {
        let data_dir = tempfile::tempdir().unwrap();

        let config = load_with(data_dir.path(), &[]).unwrap();

        assert!(!data_dir.path().join(CONFIG_FILE_NAME).exists());
        assert_eq!(config.listen, DEFAULT_LISTEN);
        assert!(!config.allow_insecure_loopback);
        assert_eq!(config.public_origin.as_str(), "https://localhost:3000");
        assert_eq!(config.registries, [Registry::parse("ghcr.io").unwrap()]);
        assert_eq!(
            config.database.url,
            format!("sqlite://{}", data_dir.path().join("canopy.db").display())
        );
        assert_eq!(
            config.plugin_cache.directory,
            data_dir.path().join("plugin-cache")
        );
        assert_eq!(
            config.object_storage,
            ObjectStorageConfig::Disk {
                directory: data_dir.path().join("files"),
            }
        );
        assert_eq!(
            config.event_bus,
            EventBusConfig::Local(InMemoryEventBusConfig::default())
        );
        assert!(!config.agents.allow_stdio);
        assert!(config.worker.enabled);
    }

    #[test]
    fn partial_toml_and_env_vars_layer_over_defaults() {
        let data_dir = tempfile::tempdir().unwrap();
        let config_path = data_dir.path().join(CONFIG_FILE_NAME);

        std::fs::write(
            &config_path,
            r#"
listen = "0.0.0.0:4000"
public_origin = "https://canopy.example"

[oidc_provider_cache]
ttl = "10m"
max_capacity = 2048

[rpc]
max_payload_bytes = 2048

[rpc.idempotency]
ttl = "1h"
lease_duration = "45s"

[plugin_executor]
invocation_timeout = "10s"
manifest_cache_capacity = 512

[worker.queue]
concurrency = 4
poll_interval = "500ms"

[worker.sweeps.sessions]
interval = "5m"

[object_storage]
backend = "bucket"
url = "s3://canopy-assets"
prefix = "prod"
multipart_max_concurrency = 4

[object_storage.options]
region = "us-east-1"

[event_bus]
backend = "redis"
url = "redis://127.0.0.1:6379/0"
channel_prefix = "prod:events"
channel_capacity = 1024
"#,
        )
        .unwrap();

        let config = load_with(
            data_dir.path(),
            &[
                ("CANOPY_SERVER_LISTEN", "127.0.0.1:4100"),
                ("CANOPY_SERVER_DATABASE__URL", "postgres://db.local/canopy"),
                ("CANOPY_SERVER_REGISTRIES", "http://127.0.0.1:5000,ghcr.io"),
                ("CANOPY_SERVER_AGENTS__ALLOW_STDIO", "true"),
                ("CANOPY_CLI_SERVER", "http://ignored.example"),
            ],
        )
        .unwrap();

        assert_eq!(
            config.listen,
            "127.0.0.1:4100".parse::<SocketAddr>().unwrap()
        );
        assert_eq!(config.public_origin.as_str(), "https://canopy.example");
        assert_eq!(config.database.url, "postgres://db.local/canopy");
        assert_eq!(config.http_hosts(), ["127.0.0.1:5000"]);
        assert!(config.agents.allow_stdio);
        assert_eq!(config.oidc_provider_cache.ttl, Duration::from_secs(600));
        assert_eq!(config.oidc_provider_cache.max_capacity.get(), 2048);
        assert_eq!(config.rpc.max_payload_bytes, 2048);
        assert_eq!(config.rpc.idempotency.ttl, Duration::from_secs(3600));
        assert_eq!(
            config.rpc.idempotency.lease_duration,
            Duration::from_secs(45)
        );
        assert_eq!(
            config.plugin_executor.invocation_timeout,
            Duration::from_secs(10)
        );
        assert_eq!(
            config
                .plugin_executor
                .manifest_cache_capacity
                .map(std::num::NonZeroUsize::get),
            Some(512)
        );
        assert_eq!(config.worker.queue.concurrency, 4);
        assert_eq!(
            config.worker.queue.poll_interval,
            Duration::from_millis(500)
        );
        assert_eq!(
            config.worker.sweeps.sessions.interval,
            Duration::from_secs(300)
        );

        assert_eq!(
            config.object_storage,
            ObjectStorageConfig::Bucket {
                url: "s3://canopy-assets".to_owned(),
                prefix: Some("prod".parse().unwrap()),
                options: std::collections::BTreeMap::from([("region".into(), "us-east-1".into())]),
                multipart_max_concurrency: NonZeroUsize::new(4).unwrap(),
            }
        );

        assert_eq!(
            config.event_bus,
            EventBusConfig::Redis(RedisEventBusConfig {
                url: "redis://127.0.0.1:6379/0".parse().unwrap(),
                channel_prefix: ChannelPrefix::new("prod:events").unwrap(),
                channel_capacity: NonZeroUsize::new(1024).unwrap(),
            })
        );
    }

    #[test]
    fn explicit_config_path_fails_when_missing() {
        let data_dir = tempfile::tempdir().unwrap();
        let missing = data_dir.path().join("missing.toml");

        let result = load_with(
            data_dir.path(),
            &[(ENV_CONFIG_PATH, missing.to_str().unwrap())],
        );

        assert!(result.is_err());
    }

    #[test]
    fn validates_public_origin_loopback_policy_and_rejects_unknown_fields() {
        let data_dir = tempfile::tempdir().unwrap();

        let http_without_opt_in = load_with(
            data_dir.path(),
            &[("CANOPY_SERVER_PUBLIC_ORIGIN", "http://localhost:3000")],
        );

        assert!(http_without_opt_in.is_err());

        let http_with_opt_in = load_with(
            data_dir.path(),
            &[
                ("CANOPY_SERVER_ALLOW_INSECURE_LOOPBACK", "true"),
                ("CANOPY_SERVER_PUBLIC_ORIGIN", "http://localhost:3000"),
            ],
        )
        .unwrap();

        assert!(http_with_opt_in.allow_insecure_loopback);
        assert_eq!(
            http_with_opt_in.public_origin.as_str(),
            "http://localhost:3000"
        );

        let non_loopback_with_opt_in = load_with(
            data_dir.path(),
            &[
                ("CANOPY_SERVER_ALLOW_INSECURE_LOOPBACK", "true"),
                ("CANOPY_SERVER_PUBLIC_ORIGIN", "https://canopy.example"),
            ],
        );

        assert!(non_loopback_with_opt_in.is_err());

        std::fs::write(
            data_dir.path().join(CONFIG_FILE_NAME),
            "unknown_setting = true\n",
        )
        .unwrap();

        assert!(load_with(data_dir.path(), &[]).is_err());
    }

    #[test]
    fn validates_registries_and_database_url() {
        let data_dir = tempfile::tempdir().unwrap();
        let config_path = data_dir.path().join(CONFIG_FILE_NAME);

        for invalid in [
            "registries = []\n",
            "registries = ['ghcr.io', 'https://ghcr.io']\n",
            "[database]\nurl = 'mysql://localhost/canopy'\n",
            "[session]\nlifetime_seconds = 0\n",
        ] {
            std::fs::write(&config_path, invalid).unwrap();

            assert!(load_with(data_dir.path(), &[]).is_err(), "{invalid}");
        }
    }
}

use anyhow::{Context, Result, ensure};
use canopy_services::authn::oauth::PublicOrigin;
use serde::Deserialize;
use std::{
    collections::BTreeSet,
    num::{NonZeroU64, NonZeroUsize},
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default)]
    pub allow_insecure_loopback_auth: bool,
    #[serde(default)]
    pub database: Database,
    pub session: Session,
    /// Browser-facing origin when a reverse proxy changes the Host header.
    pub public_origin: Option<PublicOrigin>,
    pub registries: Vec<Registry>,
    #[serde(default)]
    pub plugin_cache: Cache,
    #[serde(default)]
    pub rpc: Rpc,
    #[serde(default)]
    pub agents: Agents,
    #[serde(default)]
    pub event_bus: EventBus,
    #[serde(default)]
    pub worker: Worker,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Worker {
    pub enabled: bool,
    pub poll_interval_ms: NonZeroU64,
    pub concurrency: NonZeroUsize,
    pub lease_seconds: NonZeroU64,
    pub heartbeat_seconds: NonZeroU64,
    pub sweeps: canopy_services::tasks::WorkerSweeps,
}

impl Default for Worker {
    fn default() -> Self {
        let task = canopy_task_worker::TaskWorkerConfig::default();

        Self {
            enabled: true,
            poll_interval_ms: NonZeroU64::new(task.poll_interval.as_millis() as u64).unwrap(),
            concurrency: NonZeroUsize::new(task.concurrency).unwrap(),
            lease_seconds: NonZeroU64::new(task.lease_duration.as_secs()).unwrap(),
            heartbeat_seconds: NonZeroU64::new(task.heartbeat_interval.as_secs()).unwrap(),
            sweeps: canopy_services::tasks::WorkerSweeps::default(),
        }
    }
}

impl From<&Worker> for canopy_task_worker::TaskWorkerConfig {
    fn from(worker: &Worker) -> Self {
        Self {
            poll_interval: Duration::from_millis(worker.poll_interval_ms.get()),
            concurrency: worker.concurrency.get(),
            lease_duration: Duration::from_secs(worker.lease_seconds.get()),
            heartbeat_interval: Duration::from_secs(worker.heartbeat_seconds.get()),
            ..Self::default()
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "backend", rename_all = "snake_case", deny_unknown_fields)]
pub enum EventBus {
    Local {
        #[serde(default = "default_event_bus_channel_capacity")]
        channel_capacity: NonZeroUsize,
    },
    Redis {
        url: canopy_server_event_bus::RedisUrl,
        #[serde(default)]
        channel_prefix: canopy_server_event_bus::ChannelPrefix,
        #[serde(default = "default_event_bus_channel_capacity")]
        channel_capacity: NonZeroUsize,
    },
}

fn default_event_bus_channel_capacity() -> NonZeroUsize {
    NonZeroUsize::new(canopy_server_event_bus::InMemoryEventBusConfig::default().channel_capacity)
        .unwrap()
}

impl Default for EventBus {
    fn default() -> Self {
        Self::Local {
            channel_capacity: default_event_bus_channel_capacity(),
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Agents {
    pub allow_stdio_transport: bool,
}

#[derive(Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Database {
    pub url: String,
    pub migrate_on_startup: bool,
    pub sweep_expired: bool,
}

impl Default for Database {
    fn default() -> Self {
        Self {
            url: "sqlite://target/canopy.db".into(),
            migrate_on_startup: true,
            sweep_expired: true,
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Session {
    pub issuer: String,
    pub lifetime_seconds: u32,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Registry {
    pub host: String,
    #[serde(default)]
    pub plain_http: bool,
}

#[derive(Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Cache {
    pub directory: PathBuf,
    pub max_bytes: u64,
}
impl Default for Cache {
    fn default() -> Self {
        Self {
            directory: "target/plugin-cache".into(),
            max_bytes: 1024 * 1024 * 1024,
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Rpc {
    pub manifest_cache_capacity: NonZeroUsize,
    pub invocation_timeout_seconds: NonZeroU64,
    pub idempotency_ttl_seconds: NonZeroU64,
    pub max_module_bytes: NonZeroU64,
    pub max_payload_bytes: NonZeroUsize,
    pub max_memory_bytes: NonZeroUsize,
    pub max_stack_bytes: NonZeroUsize,
}

impl Default for Rpc {
    fn default() -> Self {
        let service = canopy_services::rpc::PluginServiceConfig::default();
        let executor = canopy_plugin_executor_quickjs::QuickJsExecutorConfig::default();

        Self {
            manifest_cache_capacity: service.manifest_cache_capacity,
            invocation_timeout_seconds: NonZeroU64::new(executor.invocation_timeout.as_secs())
                .unwrap(),
            idempotency_ttl_seconds: NonZeroU64::new(service.idempotency.ttl.as_secs()).unwrap(),
            max_module_bytes: NonZeroU64::new(executor.max_module_bytes).unwrap(),
            max_payload_bytes: NonZeroUsize::new(service.max_payload_bytes).unwrap(),
            max_memory_bytes: NonZeroUsize::new(executor.max_memory_bytes).unwrap(),
            max_stack_bytes: NonZeroUsize::new(executor.max_stack_bytes).unwrap(),
        }
    }
}

impl From<&Rpc> for canopy_services::rpc::PluginServiceConfig {
    fn from(rpc: &Rpc) -> Self {
        Self {
            manifest_cache_capacity: rpc.manifest_cache_capacity,
            max_payload_bytes: rpc.max_payload_bytes.get(),
            idempotency: canopy_services::idempotency::IdempotencyConfig {
                ttl: Duration::from_secs(rpc.idempotency_ttl_seconds.get()),
                lease_duration: Duration::from_secs(
                    rpc.invocation_timeout_seconds.get().saturating_add(30),
                ),
            },
        }
    }
}

impl From<&Rpc> for canopy_plugin_executor_quickjs::QuickJsExecutorConfig {
    fn from(rpc: &Rpc) -> Self {
        Self {
            invocation_timeout: Duration::from_secs(rpc.invocation_timeout_seconds.get()),
            max_module_bytes: rpc.max_module_bytes.get(),
            max_memory_bytes: rpc.max_memory_bytes.get(),
            max_stack_bytes: rpc.max_stack_bytes.get(),
        }
    }
}

impl Config {
    pub fn load(path: &Path) -> Result<Self> {
        let path = path
            .canonicalize()
            .context("locate canopy.toml (set CANOPY_SERVER_CONFIG to select another file)")?;
        let mut config: Self =
            toml::from_str(&std::fs::read_to_string(&path)?).context("parse canopy.toml")?;
        if let Some(origin) = &config.public_origin {
            if config.allow_insecure_loopback_auth {
                ensure!(
                    origin.is_loopback(),
                    "insecure auth is restricted to loopback development origins"
                );
            } else {
                ensure!(
                    origin.is_https(),
                    "public_origin must use https unless allow_insecure_loopback_auth is enabled"
                );
            }
        }
        ensure!(
            !config.allow_insecure_loopback_auth || config.public_origin.is_some(),
            "insecure local auth requires an explicit loopback public_origin"
        );
        ensure!(
            !config.registries.is_empty(),
            "at least one plugin registry is required"
        );

        let mut hosts = BTreeSet::new();

        for registry in &config.registries {
            ensure!(
                !registry.host.is_empty()
                    && !registry.host.contains(['/', '@', '?', '#'])
                    && !registry.host.chars().any(char::is_whitespace),
                "invalid registry host"
            );
            ensure!(hosts.insert(&registry.host), "duplicate registry host");
        }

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

        ensure!(
            config.plugin_cache.max_bytes > 0,
            "cache budget must be positive"
        );
        if config.plugin_cache.directory.is_relative() {
            config.plugin_cache.directory = path
                .parent()
                .context("configuration directory")?
                .join(&config.plugin_cache.directory);
        }

        Ok(config)
    }

    pub fn http_hosts(&self) -> Vec<String> {
        self.registries
            .iter()
            .filter(|registry| registry.plain_http)
            .map(|registry| registry.host.clone())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session_settings() -> &'static str {
        "\n[session]\nissuer = 'https://canopy.example.com'\nlifetime_seconds = 3600\n"
    }

    #[test]
    fn defaults_relative_paths_and_registry_validation() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("canopy.toml");
        let text = "[[registries]]\nhost = 'localhost:5000'\nplain_http = true\n";
        let text = format!("{text}{}", session_settings());
        std::fs::write(&path, &text).unwrap();
        let config = Config::load(&path).unwrap();

        assert_eq!(
            config.plugin_cache.directory,
            directory
                .path()
                .canonicalize()
                .unwrap()
                .join("target/plugin-cache")
        );

        assert_eq!(config.http_hosts(), ["localhost:5000"]);

        std::fs::write(
            &path,
            text.replace("host = 'localhost:5000'", "host = 'invalid/host'"),
        )
        .unwrap();

        assert!(Config::load(&path).is_err());

        std::fs::write(&path, format!("{text}\n[plugin_cache]\nmax_bytes = 0\n")).unwrap();
        assert!(Config::load(&path).is_err());
    }

    #[test]
    fn public_origin_is_validated_and_normalized() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("canopy.toml");
        let text = "[[registries]]\nhost = 'localhost:5000'\n";
        let text = format!("{text}{}", session_settings());

        for origin in ["https://canopy.example/", "https://localhost:3000"] {
            std::fs::write(&path, format!("public_origin = '{origin}'\n{text}")).unwrap();
            assert_eq!(
                Config::load(&path)
                    .unwrap()
                    .public_origin
                    .as_ref()
                    .map(PublicOrigin::as_str),
                Some(origin.trim_end_matches('/'))
            );
        }

        for origin in ["http://localhost:3000", "http://[::1]:3000"] {
            std::fs::write(&path, format!("public_origin = '{origin}'\n{text}")).unwrap();
            assert!(Config::load(&path).is_err(), "{origin} requires dev opt-in");

            std::fs::write(
                &path,
                format!("allow_insecure_loopback_auth = true\npublic_origin = '{origin}'\n{text}"),
            )
            .unwrap();
            assert_eq!(
                Config::load(&path)
                    .unwrap()
                    .public_origin
                    .as_ref()
                    .map(PublicOrigin::as_str),
                Some(origin)
            );
        }

        for origin in [
            "",
            "null",
            "/relative",
            "http://canopy.example",
            "ftp://localhost",
            "http://user@localhost",
            "https://localhost/path",
            "https://localhost?query",
            "https://localhost/#fragment",
        ] {
            std::fs::write(&path, format!("public_origin = '{origin}'\n{text}")).unwrap();
            assert!(Config::load(&path).is_err(), "{origin}");
        }
    }

    #[test]
    fn database_url_validation_and_resolution() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("canopy.toml");
        let base = format!(
            "[[registries]]\nhost = 'localhost:5000'\n{}",
            session_settings()
        );

        std::fs::write(&path, &base).unwrap();
        let config = Config::load(&path).unwrap();

        assert_eq!(
            config.database.url,
            format!(
                "sqlite://{}",
                directory
                    .path()
                    .canonicalize()
                    .unwrap()
                    .join("target/canopy.db")
                    .display()
            )
        );

        for valid in [
            "sqlite::memory:",
            "sqlite:///tmp/canopy.db",
            "postgresql://canopy:secret@localhost:5432/canopy",
            "postgres://canopy:secret@localhost:5432/canopy",
        ] {
            std::fs::write(&path, format!("{base}\n[database]\nurl = '{valid}'\n")).unwrap();
            assert_eq!(Config::load(&path).unwrap().database.url, valid);
        }

        for invalid in ["", "ws://127.0.0.1:8000", "mysql://localhost/canopy"] {
            std::fs::write(&path, format!("{base}\n[database]\nurl = '{invalid}'\n")).unwrap();
            assert!(Config::load(&path).is_err(), "{invalid}");
        }
    }

    #[test]
    fn rpc_config_uses_defaults_and_accepts_overrides() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("canopy.toml");
        let base = format!(
            "[[registries]]\nhost = 'localhost:5000'\n{}",
            session_settings()
        );

        std::fs::write(&path, &base).unwrap();

        let default_config = Config::load(&path).unwrap();
        let rpc_config = canopy_services::rpc::PluginServiceConfig::from(&default_config.rpc);
        let executor_config =
            canopy_plugin_executor_quickjs::QuickJsExecutorConfig::from(&default_config.rpc);

        assert_eq!(rpc_config.manifest_cache_capacity.get(), 256);
        assert_eq!(rpc_config.idempotency.ttl, Duration::from_secs(86_400));
        assert_eq!(
            rpc_config.idempotency.lease_duration,
            Duration::from_secs(35)
        );
        assert_eq!(executor_config.invocation_timeout, Duration::from_secs(5));

        std::fs::write(
            &path,
            format!(
                "{base}\n[rpc]\nmanifest_cache_capacity = 512\ninvocation_timeout_seconds = 10\nidempotency_ttl_seconds = 3600\n"
            ),
        )
        .unwrap();

        let custom_config = Config::load(&path).unwrap();
        let custom_rpc = canopy_services::rpc::PluginServiceConfig::from(&custom_config.rpc);
        let custom_executor =
            canopy_plugin_executor_quickjs::QuickJsExecutorConfig::from(&custom_config.rpc);

        assert_eq!(custom_rpc.manifest_cache_capacity.get(), 512);
        assert_eq!(custom_rpc.idempotency.ttl, Duration::from_secs(3600));
        assert_eq!(
            custom_rpc.idempotency.lease_duration,
            Duration::from_secs(40)
        );
        assert_eq!(custom_executor.invocation_timeout, Duration::from_secs(10));

        std::fs::write(
            &path,
            format!("{base}\n[rpc]\nmanifest_cache_capacity = 0\n"),
        )
        .unwrap();
        assert!(Config::load(&path).is_err());
    }

    #[test]
    fn agents_config_disallows_stdio_by_default_and_accepts_override() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("canopy.toml");

        let base = format!(
            "[[registries]]\nhost = 'localhost:5000'\n{}",
            session_settings()
        );

        std::fs::write(&path, &base).unwrap();

        let default_config = Config::load(&path).unwrap();

        assert!(!default_config.agents.allow_stdio_transport);

        std::fs::write(
            &path,
            format!("{base}\n[agents]\nallow_stdio_transport = true\n"),
        )
        .unwrap();

        let custom_config = Config::load(&path).unwrap();

        assert!(custom_config.agents.allow_stdio_transport);
    }

    #[test]
    fn event_bus_config_defaults_to_local_and_validates_redis() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("canopy.toml");

        let base = format!(
            "[[registries]]\nhost = 'localhost:5000'\n{}",
            session_settings()
        );

        std::fs::write(&path, &base).unwrap();

        let default_config = Config::load(&path).unwrap();

        assert_eq!(
            default_config.event_bus,
            EventBus::Local {
                channel_capacity: NonZeroUsize::new(256).unwrap(),
            }
        );

        std::fs::write(
            &path,
            format!("{base}\n[event_bus]\nbackend = 'local'\nchannel_capacity = 512\n"),
        )
        .unwrap();

        assert_eq!(
            Config::load(&path).unwrap().event_bus,
            EventBus::Local {
                channel_capacity: NonZeroUsize::new(512).unwrap(),
            }
        );

        std::fs::write(
            &path,
            format!("{base}\n[event_bus]\nbackend = 'redis'\nurl = 'redis://127.0.0.1:6379/0'\n"),
        )
        .unwrap();

        assert_eq!(
            Config::load(&path).unwrap().event_bus,
            EventBus::Redis {
                url: "redis://127.0.0.1:6379/0".parse().unwrap(),
                channel_prefix: canopy_server_event_bus::ChannelPrefix::default(),
                channel_capacity: NonZeroUsize::new(256).unwrap(),
            }
        );

        std::fs::write(
            &path,
            format!(
                "{base}\n[event_bus]\nbackend = 'redis'\nurl = 'rediss://user:pass@redis.example:6380'\nchannel_prefix = 'prod:events'\nchannel_capacity = 1024\n"
            ),
        )
        .unwrap();

        assert_eq!(
            Config::load(&path).unwrap().event_bus,
            EventBus::Redis {
                url: "rediss://user:pass@redis.example:6380".parse().unwrap(),
                channel_prefix: "prod:events".parse().unwrap(),
                channel_capacity: NonZeroUsize::new(1024).unwrap(),
            }
        );

        for invalid in [
            "[event_bus]\nbackend = 'redis'\n",
            "[event_bus]\nbackend = 'redis'\nurl = 'http://127.0.0.1:6379'\n",
            "[event_bus]\nbackend = 'redis'\nurl = 'redis://'\nchannel_prefix = ''\n",
            "[event_bus]\nbackend = 'redis'\nurl = 'redis://127.0.0.1:6379'\nchannel_prefix = 'has space'\n",
            "[event_bus]\nbackend = 'redis'\nurl = 'redis://127.0.0.1:6379'\nchannel_capacity = 0\n",
            "[event_bus]\nbackend = 'local'\nurl = 'redis://127.0.0.1:6379'\n",
            "[event_bus]\nbackend = 'unknown'\n",
        ] {
            std::fs::write(&path, format!("{base}\n{invalid}")).unwrap();

            assert!(Config::load(&path).is_err(), "{invalid}");
        }
    }

    #[test]
    fn worker_config_defaults_to_in_process_and_accepts_overrides() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("canopy.toml");

        let base = format!(
            "[[registries]]\nhost = 'localhost:5000'\n{}",
            session_settings()
        );

        std::fs::write(&path, &base).unwrap();

        let default_config = Config::load(&path).unwrap();

        assert!(default_config.worker.enabled);
        assert_eq!(default_config.worker.concurrency.get(), 16);

        std::fs::write(
            &path,
            format!(
                "{base}\n[worker]\nenabled = false\nconcurrency = 4\npoll_interval_ms = 500\n[worker.sweeps.idempotency_keys]\ninterval_seconds = 120\nbatch_size = 500\n[worker.sweeps.terminal_tasks]\nretention_seconds = 3600\n[worker.sweeps.sessions]\ninterval_seconds = 300\n"
            ),
        )
        .unwrap();

        let custom_config = Config::load(&path).unwrap();
        let task_config = canopy_task_worker::TaskWorkerConfig::from(&custom_config.worker);
        let idempotency_sweep =
            canopy_services::idempotency::tasks::SweepIdempotencyKeysConfig::from(
                &custom_config.worker.sweeps.idempotency_keys,
            );
        let terminal_tasks_sweep = canopy_services::tasks::SweepTerminalTasksConfig::from(
            &custom_config.worker.sweeps.terminal_tasks,
        );
        let sessions_sweep = canopy_services::authn::tasks::SweepSessionsConfig::from(
            &custom_config.worker.sweeps.sessions,
        );

        assert!(!custom_config.worker.enabled);
        assert_eq!(task_config.concurrency, 4);
        assert_eq!(task_config.poll_interval, Duration::from_millis(500));
        assert_eq!(idempotency_sweep.interval, Duration::from_secs(120));
        assert_eq!(idempotency_sweep.batch_size, 500);
        assert_eq!(terminal_tasks_sweep.retention, Duration::from_secs(3600));
        assert_eq!(sessions_sweep.interval, Duration::from_secs(300));
    }
}

use anyhow::{Context, Result, ensure};
use canopy_services::oauth::PublicOrigin;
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
}

#[derive(Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Database {
    pub url: String,
    pub migrate_on_startup: bool,
}

impl Default for Database {
    fn default() -> Self {
        Self {
            url: "sqlite://target/canopy.db".into(),
            migrate_on_startup: true,
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Session {
    pub issuer: String,
    pub audience: String,
    pub key_id: String,
    pub lifetime_seconds: u32,
    pub private_key_file: PathBuf,
    pub public_key_file: PathBuf,
}

impl Session {
    pub fn token_config(&self) -> canopy_services::authn::SessionTokenConfig {
        canopy_services::authn::SessionTokenConfig {
            issuer: self.issuer.clone(),
            audience: self.audience.clone(),
            key_id: self.key_id.clone(),
            lifetime_seconds: self.lifetime_seconds,
        }
    }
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
    pub max_component_bytes: NonZeroU64,
    pub max_payload_bytes: NonZeroUsize,
    pub max_memory_bytes: NonZeroUsize,
    pub max_fuel: NonZeroU64,
}

impl Default for Rpc {
    fn default() -> Self {
        let service = canopy_services::rpc::PluginServiceConfig::default();
        let executor = canopy_plugin_executor_wasmtime::WasmtimeExecutorConfig::default();

        Self {
            manifest_cache_capacity: service.manifest_cache_capacity,
            invocation_timeout_seconds: NonZeroU64::new(executor.invocation_timeout.as_secs())
                .unwrap(),
            max_component_bytes: NonZeroU64::new(executor.max_component_bytes).unwrap(),
            max_payload_bytes: NonZeroUsize::new(service.max_payload_bytes).unwrap(),
            max_memory_bytes: NonZeroUsize::new(executor.max_memory_bytes).unwrap(),
            max_fuel: NonZeroU64::new(executor.max_fuel).unwrap(),
        }
    }
}

impl From<&Rpc> for canopy_services::rpc::PluginServiceConfig {
    fn from(rpc: &Rpc) -> Self {
        Self {
            manifest_cache_capacity: rpc.manifest_cache_capacity,
            max_payload_bytes: rpc.max_payload_bytes.get(),
        }
    }
}

impl From<&Rpc> for canopy_plugin_executor_wasmtime::WasmtimeExecutorConfig {
    fn from(rpc: &Rpc) -> Self {
        Self {
            invocation_timeout: Duration::from_secs(rpc.invocation_timeout_seconds.get()),
            max_component_bytes: rpc.max_component_bytes.get(),
            max_memory_bytes: rpc.max_memory_bytes.get(),
            max_fuel: rpc.max_fuel.get(),
        }
    }
}

impl Config {
    pub fn load(path: &Path) -> Result<Self> {
        let path = path
            .canonicalize()
            .context("locate canopy.toml (set CANOPY_CONFIG to select another file)")?;
        let mut config: Self =
            toml::from_str(&std::fs::read_to_string(&path)?).context("parse canopy.toml")?;
        if config.session.private_key_file.is_relative() {
            config.session.private_key_file = path
                .parent()
                .context("configuration directory")?
                .join(&config.session.private_key_file);
        }
        if config.session.public_key_file.is_relative() {
            config.session.public_key_file = path
                .parent()
                .context("configuration directory")?
                .join(&config.session.public_key_file);
        }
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
        "\n[session]\nissuer = 'https://canopy.example.com'\naudience = 'canopy-web'\nkey_id = 'test'\nlifetime_seconds = 3600\nprivate_key_file = 'secrets/session.pem'\npublic_key_file = 'secrets/session-public.pem'\n"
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
            canopy_plugin_executor_wasmtime::WasmtimeExecutorConfig::from(&default_config.rpc);

        assert_eq!(rpc_config.manifest_cache_capacity.get(), 256);
        assert_eq!(executor_config.invocation_timeout, Duration::from_secs(5));

        std::fs::write(
            &path,
            format!(
                "{base}\n[rpc]\nmanifest_cache_capacity = 512\ninvocation_timeout_seconds = 10\n"
            ),
        )
        .unwrap();

        let custom_config = Config::load(&path).unwrap();
        let custom_rpc = canopy_services::rpc::PluginServiceConfig::from(&custom_config.rpc);
        let custom_executor =
            canopy_plugin_executor_wasmtime::WasmtimeExecutorConfig::from(&custom_config.rpc);

        assert_eq!(custom_rpc.manifest_cache_capacity.get(), 512);
        assert_eq!(custom_executor.invocation_timeout, Duration::from_secs(10));

        std::fs::write(
            &path,
            format!("{base}\n[rpc]\nmanifest_cache_capacity = 0\n"),
        )
        .unwrap();
        assert!(Config::load(&path).is_err());
    }
}

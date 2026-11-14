use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default)]
    pub allow_insecure_loopback_auth: bool,
    pub session: Session,
    pub root_plugin: String,
    pub root_instance_id: Option<canopy_server_repositories::plugin_instance::PluginInstanceId>,
    /// Browser-facing origin when a reverse proxy changes the Host header.
    pub public_origin: Option<String>,
    pub registries: Vec<Registry>,
    #[serde(default)]
    pub plugin_cache: Cache,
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
    pub fn token_config(&self) -> canopy_services::auth::SessionTokenConfig {
        canopy_services::auth::SessionTokenConfig {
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
        if let Some(origin) = &mut config.public_origin {
            *origin = origin.trim_end_matches('/').to_owned();
            let uri: axum::http::Uri = origin.parse().context("invalid public_origin")?;
            let authority = uri.authority().context("public_origin requires a host")?;
            if config.allow_insecure_loopback_auth {
                ensure!(
                    matches!(authority.host(), "localhost" | "127.0.0.1" | "[::1]"),
                    "insecure auth is restricted to loopback development origins"
                );
            }
            ensure!(
                matches!(uri.scheme_str(), Some("http" | "https"))
                    && authority
                        .as_str()
                        .bytes()
                        .all(|byte| { byte.is_ascii_alphanumeric() || b".:-[]".contains(&byte) })
                    && *origin == format!("{}://{authority}", uri.scheme_str().unwrap_or_default()),
                "public_origin must be an HTTP(S) origin without a path, query, or credentials"
            );
        }
        ensure!(
            !config.allow_insecure_loopback_auth || config.public_origin.is_some(),
            "insecure local auth requires an explicit loopback public_origin"
        );
        let source = config.root_reference()?;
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
            hosts.contains(&source.registry().to_string()),
            "root plugin registry is not configured"
        );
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
        config.root_identity()?;

        Ok(config)
    }
    fn root_reference(&self) -> Result<oci_client::Reference> {
        let host = self
            .root_plugin
            .split('/')
            .next()
            .context("missing registry")?;
        ensure!(
            self.root_plugin.contains('/')
                && (host.contains('.') || host.contains(':') || host == "localhost"),
            "root plugin requires a fully qualified OCI reference"
        );

        self.root_plugin
            .parse()
            .context("invalid root plugin reference")
    }

    pub fn root_identity(&self) -> Result<canopy_plugin_cache::PluginIdentity> {
        let reference = self.root_reference()?;
        ensure!(
            reference.digest().is_none(),
            "root plugin must use a version tag; digest references are not supported by the plugin cache"
        );

        Ok(canopy_plugin_cache::PluginIdentity {
            name: reference.repository().parse()?,
            version: reference
                .tag()
                .context("root plugin requires a version tag")?
                .parse()?,
        })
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
        let text = "root_plugin = 'localhost:5000/example/plugin:1.0.0'\n[[registries]]\nhost = 'localhost:5000'\nplain_http = true\n";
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
            text.replace("host = 'localhost:5000'", "host = 'ghcr.io'"),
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
        let text = "root_plugin = 'localhost:5000/example/plugin:1.0.0'\n[[registries]]\nhost = 'localhost:5000'\n";
        let text = format!("{text}{}", session_settings());
        for origin in [
            "http://localhost:3000",
            "https://canopy.example/",
            "http://[::1]:3000",
        ] {
            std::fs::write(&path, format!("public_origin = '{origin}'\n{text}")).unwrap();
            assert_eq!(
                Config::load(&path).unwrap().public_origin.as_deref(),
                Some(origin.trim_end_matches('/'))
            );
        }
        for origin in [
            "",
            "null",
            "/relative",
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
}

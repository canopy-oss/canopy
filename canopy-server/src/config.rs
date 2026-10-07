use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub root_plugin: String,
    pub registries: Vec<Registry>,
    #[serde(default)]
    pub plugin_cache: Cache,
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
            directory: "cache/plugins".into(),
            max_bytes: 1024 * 1024 * 1024,
        }
    }
}

impl Config {
    pub fn load(path: &Path) -> Result<Self> {
        let path = path
            .canonicalize()
            .context("locate canopy.toml (use --config to select another file)")?;
        let mut config: Self =
            toml::from_str(&std::fs::read_to_string(&path)?).context("parse canopy.toml")?;
        let source = canopy_plugin_package::registry::reference(&config.root_plugin)?;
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
    #[test]
    fn defaults_relative_paths_and_registry_validation() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("canopy.toml");
        let text = "root_plugin = 'localhost:5000/example:1.0.0'\n[[registries]]\nhost = 'localhost:5000'\nplain_http = true\n";
        std::fs::write(&path, text).unwrap();
        let config = Config::load(&path).unwrap();
        assert_eq!(
            config.plugin_cache.directory,
            directory
                .path()
                .canonicalize()
                .unwrap()
                .join("cache/plugins")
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
}

use std::{
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use canopy_protocol::{JsonObject, PluginName};
use serde::{Deserialize, Serialize};

const DEFAULT_ROOT_PLUGIN_NAME: &str = "@canopy/plugin-workspace";
const DEFAULT_PLUGINS_SUBDIR: &str = "plugins";
const SHIPPED_PLUGINS_RELATIVE: &str = "share/canopy/plugins";

/// Server-wide default plugin directory discovery and initial tenant root settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DefaultPluginsConfig {
    pub include_shipped: bool,
    pub directory: Option<PathBuf>,
    pub root: PluginName,
    pub root_config: JsonObject,
}

impl Default for DefaultPluginsConfig {
    fn default() -> Self {
        Self {
            include_shipped: true,
            directory: None,
            root: PluginName::new(DEFAULT_ROOT_PLUGIN_NAME)
                .expect("valid default root plugin name"),
            root_config: JsonObject::new(),
        }
    }
}

impl DefaultPluginsConfig {
    /// Resolves a relative explicit `directory` against `data_dir`.
    pub(crate) fn resolve_relative_to(&mut self, data_dir: &Path) {
        if let Some(directory) = &mut self.directory
            && directory.is_relative()
        {
            *directory = data_dir.join(&*directory);
        }
    }

    /// Discovers bundled `.tgz` plugin archive paths from the shipped install directory and the drop-in directory.
    pub fn discover_archives(
        &self,
        data_dir: &Path,
        exe_path: Option<&Path>,
    ) -> Result<Vec<PathBuf>> {
        let mut archives = Vec::new();

        if self.include_shipped
            && let Some(shipped_dir) = shipped_plugins_dir(exe_path)
            && shipped_dir.is_dir()
        {
            collect_tgz_paths(&shipped_dir, &mut archives)?;
        }

        match &self.directory {
            Some(explicit_dir) => {
                ensure!(
                    explicit_dir.is_dir(),
                    "configured default_plugins.directory does not exist or is not a directory: {}",
                    explicit_dir.display(),
                );

                collect_tgz_paths(explicit_dir, &mut archives)?;
            }
            None => {
                let default_dir = data_dir.join(DEFAULT_PLUGINS_SUBDIR);

                if default_dir.is_dir() {
                    collect_tgz_paths(&default_dir, &mut archives)?;
                }
            }
        }

        Ok(archives)
    }
}

fn shipped_plugins_dir(exe_path: Option<&Path>) -> Option<PathBuf> {
    let exe_dir = exe_path?.parent()?;
    let prefix = exe_dir.parent()?;

    Some(prefix.join(SHIPPED_PLUGINS_RELATIVE))
}

fn collect_tgz_paths(dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    let mut paths: Vec<PathBuf> = fs::read_dir(dir)
        .with_context(|| format!("read plugin directory {}", dir.display()))?
        .collect::<std::io::Result<Vec<_>>>()
        .with_context(|| format!("iterate plugin directory {}", dir.display()))?
        .into_iter()
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file()
                && path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("tgz"))
        })
        .collect();

    paths.sort();
    out.extend(paths);

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_toml(src: &str) -> Result<DefaultPluginsConfig, config::ConfigError> {
        config::Config::builder()
            .add_source(config::File::from_str(src, config::FileFormat::Toml))
            .build()?
            .try_deserialize()
    }

    #[test]
    fn default_root_plugin_parses_package_name_and_rejects_invalid_values() {
        let parsed = parse_toml(r#"root = "@acme/shell""#).unwrap();

        assert_eq!(parsed.root, "@acme/shell".parse().unwrap());
        assert!(parse_toml(r#"root = """#).is_err());
        assert!(parse_toml(r#"root = "not valid!""#).is_err());
        assert!(parse_toml(r#"root = "UPPERCASE""#).is_err());
    }

    #[test]
    fn load_archives_layers_shipped_dir_before_data_dir_or_explicit_dir() {
        let temp = tempfile::tempdir().unwrap();
        let prefix = temp.path().join("usr/local");
        let exe_path = prefix.join("bin/canopy-server");
        let shipped_dir = prefix.join("share/canopy/plugins");
        let data_dir = temp.path().join("data");
        let default_dropin = data_dir.join("plugins");

        fs::create_dir_all(exe_path.parent().unwrap()).unwrap();
        fs::create_dir_all(&shipped_dir).unwrap();
        fs::create_dir_all(&default_dropin).unwrap();

        fs::write(shipped_dir.join("a.tgz"), b"shipped-a").unwrap();
        fs::write(shipped_dir.join("ignored.txt"), b"nope").unwrap();
        fs::write(default_dropin.join("b.tgz"), b"dropin-b").unwrap();

        let cfg = DefaultPluginsConfig::default();

        let archives = cfg.discover_archives(&data_dir, Some(&exe_path)).unwrap();

        assert_eq!(
            archives,
            vec![shipped_dir.join("a.tgz"), default_dropin.join("b.tgz")]
        );

        let missing_explicit = DefaultPluginsConfig {
            directory: Some(temp.path().join("does-not-exist")),
            ..DefaultPluginsConfig::default()
        };

        assert!(
            missing_explicit
                .discover_archives(&data_dir, Some(&exe_path))
                .is_err()
        );
    }
}

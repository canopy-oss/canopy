use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use canopy_plugin_registry::{InvalidFilePath, PluginFilePath};
use serde::Deserialize;

use crate::{
    build::binary_name::BinaryName,
    package::{NormalizedPath, NormalizedPathError},
};

pub(crate) const SUPPORTED_DIOXUS_VERSION_PREFIX: &str = "0.7.";

/// Relative browser entrypoint paths resolved from a Dioxus build manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entrypoint {
    pub module: String,
    pub wasm: String,
}

/// Errors returned when parsing or resolving a [`DioxusManifest`].
#[derive(Debug, thiserror::Error)]
pub enum DioxusManifestError {
    #[error("parse Dioxus build manifest: {0}")]
    Parse(#[source] anyhow::Error),
    #[error("unsupported Dioxus build manifest version '{0}'")]
    UnsupportedVersion(String),
    #[error("ambiguous Dioxus source artifact {}", .0.display())]
    AmbiguousSourceArtifact(PathBuf),
    #[error("Dioxus manifest has no main artifact {}", .0.display())]
    MissingMainArtifact(PathBuf),
    #[error("ambiguous Dioxus entrypoint {}", .0.display())]
    AmbiguousEntrypoint(PathBuf),
    #[error(transparent)]
    InvalidFilePath(#[from] InvalidFilePath),
    #[error(transparent)]
    Path(#[from] NormalizedPathError),
}

#[derive(Debug, Deserialize)]
struct DioxusAsset {
    bundled_path: String,
}

/// Parsed Dioxus 0.7 release-web `.manifest.json`.
#[derive(Debug, Deserialize)]
pub struct DioxusManifest {
    cli_version: String,
    assets: BTreeMap<String, Vec<DioxusAsset>>,
}

impl DioxusManifest {
    pub fn from_slice(bytes: &[u8]) -> Result<Self, DioxusManifestError> {
        let manifest: Self = serde_json::from_slice(bytes)
            .map_err(|error| DioxusManifestError::Parse(error.into()))?;

        if !manifest
            .cli_version
            .starts_with(SUPPORTED_DIOXUS_VERSION_PREFIX)
        {
            return Err(DioxusManifestError::UnsupportedVersion(
                manifest.cli_version,
            ));
        }

        Ok(manifest)
    }

    pub fn resolve_entrypoint(
        &self,
        platform_dir: &Path,
        bin: &BinaryName,
    ) -> Result<Entrypoint, DioxusManifestError> {
        let source = platform_dir.join("public").join("wasm");
        let module_source = source.join(bin.as_str()).with_extension("js");
        let wasm_source = source.join(format!("{bin}_bg")).with_extension("wasm");

        Ok(Entrypoint {
            module: self.resolve_asset(&module_source)?,
            wasm: self.resolve_asset(&wasm_source)?,
        })
    }

    fn resolve_asset(&self, source_path: &Path) -> Result<String, DioxusManifestError> {
        let source_normalized = NormalizedPath::try_from(source_path)?;
        let mut matches = Vec::new();

        for (path, entries) in &self.assets {
            if NormalizedPath::try_from(Path::new(path))? == source_normalized {
                matches.push(entries);
            }
        }

        if matches.len() > 1 {
            return Err(DioxusManifestError::AmbiguousSourceArtifact(
                source_path.to_path_buf(),
            ));
        }

        let entries = matches
            .first()
            .copied()
            .ok_or_else(|| DioxusManifestError::MissingMainArtifact(source_path.to_path_buf()))?;

        if entries.len() != 1 {
            return Err(DioxusManifestError::AmbiguousEntrypoint(
                source_path.to_path_buf(),
            ));
        }

        PluginFilePath::new(&entries[0].bundled_path)?;

        Ok(format!("assets/{}", entries[0].bundled_path))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_js_and_wasm_entrypoints() {
        let temp = tempfile::tempdir().unwrap();
        let platform_dir = temp.path().join("release/web");
        let public = platform_dir.join("public");

        let json = serde_json::json!({
            "cli_version": "0.7.10",
            "assets": {
                public.join("wasm/app.js").to_str().unwrap(): [{"bundled_path": "app-123.js"}],
                public.join("wasm/app_bg.wasm").to_str().unwrap(): [{"bundled_path": "app_bg-456.wasm"}]
            }
        });

        let manifest = DioxusManifest::from_slice(&serde_json::to_vec(&json).unwrap()).unwrap();
        let bin: BinaryName = "app".parse().unwrap();

        let entrypoint = manifest.resolve_entrypoint(&platform_dir, &bin).unwrap();

        assert_eq!(entrypoint.module, "assets/app-123.js");
        assert_eq!(entrypoint.wasm, "assets/app_bg-456.wasm");
    }

    #[test]
    fn rejects_unsupported_cli_version() {
        let json = serde_json::json!({
            "cli_version": "0.6.0",
            "assets": {}
        });

        let error = DioxusManifest::from_slice(&serde_json::to_vec(&json).unwrap()).unwrap_err();

        assert!(matches!(error, DioxusManifestError::UnsupportedVersion(_)));
    }

    #[test]
    fn rejects_missing_and_ambiguous_entrypoints() {
        let temp = tempfile::tempdir().unwrap();
        let platform_dir = temp.path().join("release/web");
        let public = platform_dir.join("public");
        let bin: BinaryName = "app".parse().unwrap();

        let missing_json = serde_json::json!({
            "cli_version": "0.7.10",
            "assets": {}
        });

        let missing =
            DioxusManifest::from_slice(&serde_json::to_vec(&missing_json).unwrap()).unwrap();

        assert!(matches!(
            missing.resolve_entrypoint(&platform_dir, &bin),
            Err(DioxusManifestError::MissingMainArtifact(_))
        ));

        let ambiguous_json = serde_json::json!({
            "cli_version": "0.7.10",
            "assets": {
                public.join("wasm/app.js").to_str().unwrap(): [
                    {"bundled_path": "a.js"},
                    {"bundled_path": "b.js"}
                ]
            }
        });

        let ambiguous =
            DioxusManifest::from_slice(&serde_json::to_vec(&ambiguous_json).unwrap()).unwrap();

        assert!(matches!(
            ambiguous.resolve_entrypoint(&platform_dir, &bin),
            Err(DioxusManifestError::AmbiguousEntrypoint(_))
        ));
    }

    #[test]
    fn rejects_invalid_bundled_path() {
        let temp = tempfile::tempdir().unwrap();
        let platform_dir = temp.path().join("release/web");
        let public = platform_dir.join("public");
        let bin: BinaryName = "app".parse().unwrap();

        let json = serde_json::json!({
            "cli_version": "0.7.10",
            "assets": {
                public.join("wasm/app.js").to_str().unwrap(): [{"bundled_path": "../escape.js"}],
                public.join("wasm/app_bg.wasm").to_str().unwrap(): [{"bundled_path": "app_bg.wasm"}]
            }
        });

        let manifest = DioxusManifest::from_slice(&serde_json::to_vec(&json).unwrap()).unwrap();

        assert!(matches!(
            manifest.resolve_entrypoint(&platform_dir, &bin),
            Err(DioxusManifestError::InvalidFilePath(_))
        ));
    }
}

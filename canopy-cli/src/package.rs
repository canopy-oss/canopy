use anyhow::{Context, Result, ensure};
use canopy_plugin_registry::PluginFilePath;

use serde::Deserialize;
use std::collections::BTreeMap;
use std::fs::File;
use std::path::Path;

pub(crate) struct Entrypoint {
    pub module: String,
    pub wasm: String,
}

#[derive(Deserialize)]
struct DioxusManifest {
    cli_version: String,
    assets: BTreeMap<String, Vec<DioxusAsset>>,
}

#[derive(Deserialize)]
struct DioxusAsset {
    bundled_path: String,
}

pub(crate) fn resolve_entrypoint(platform_dir: &Path, bin: &str) -> Result<Entrypoint> {
    let path = platform_dir.join(".manifest.json");
    let manifest: DioxusManifest =
        serde_json::from_reader(File::open(&path).with_context(|| {
            format!(
                "open Dioxus build manifest {}; expected CLI 0.7 release-web output",
                path.display()
            )
        })?)
        .context("parse Dioxus build manifest")?;
    ensure!(
        manifest.cli_version.starts_with("0.7."),
        "unsupported Dioxus build manifest version"
    );

    let public = platform_dir.join("public");
    let source = public.join("wasm");
    let resolve = |source_path: &Path| -> Result<String> {
        // Dioxus identifies the main glue/Wasm by their original absolute source
        // paths and maps them to hashed filenames. Extra assets are irrelevant.
        let source_path_normalized = crate::paths::normalize(source_path)?;
        let mut matches = Vec::new();
        for (path, entries) in &manifest.assets {
            if crate::paths::normalize(Path::new(path))? == source_path_normalized {
                matches.push(entries);
            }
        }
        ensure!(
            matches.len() <= 1,
            "ambiguous Dioxus source artifact {}",
            source_path.display()
        );

        let entries = matches.first().copied().with_context(|| {
            format!(
                "Dioxus manifest has no main artifact {}",
                source_path.display()
            )
        })?;
        ensure!(
            entries.len() == 1,
            "ambiguous Dioxus entrypoint {}",
            source_path.display()
        );
        PluginFilePath::new(&entries[0].bundled_path)?;
        let path = format!("assets/{}", entries[0].bundled_path);
        ensure!(
            public.join(&path).is_file(),
            "Dioxus entrypoint is missing: {path}"
        );

        Ok(path)
    };

    Ok(Entrypoint {
        module: resolve(&source.join(bin).with_extension("js"))?,
        wasm: resolve(&source.join(format!("{bin}_bg")).with_extension("wasm"))?,
    })
}

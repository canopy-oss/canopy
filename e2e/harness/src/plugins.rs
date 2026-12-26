//! Building and caching bundled first-party plugin `.tgz` archives for E2E runs.

use std::{
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use canopy_cli::build::{BuildRequest, PluginBuildService};
use flate2::{Compression, write::GzEncoder};
use tokio::sync::OnceCell;

const FIRST_PARTY_PLUGINS: [&str; 4] = [
    "plugins/workspace",
    "plugins/chat",
    "plugins/todo",
    "plugins/document",
];

static PACKED_PLUGINS_DIR: OnceCell<PathBuf> = OnceCell::const_new();

/// Resolves the workspace root directory from `CARGO_MANIFEST_DIR`.
pub fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("e2e dir")
        .parent()
        .expect("workspace root")
        .to_path_buf()
}

/// Ensures all four first-party plugins are built and packed into `.tgz` archives once.
pub async fn ensure_default_plugins_dir() -> Result<PathBuf> {
    if let Ok(prebuilt) = std::env::var("CANOPY_E2E_PLUGINS_DIR")
        && !prebuilt.trim().is_empty()
    {
        return Ok(PathBuf::from(prebuilt));
    }

    let dir = PACKED_PLUGINS_DIR
        .get_or_try_init(|| async {
            let root = workspace_root();
            let cache_dir = root.join("target/e2e-plugins");
            let ready_marker = cache_dir.join(".ready");

            fs::create_dir_all(&cache_dir).context("create target/e2e-plugins")?;

            // Serialize across parallel test binaries with an atomic lock file.
            let lock_path = cache_dir.join(".build.lock");

            loop {
                if ready_marker.is_file() {
                    return Ok::<PathBuf, anyhow::Error>(cache_dir.clone());
                }

                match fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&lock_path)
                {
                    Ok(_) => break,
                    Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                    }
                    Err(err) => return Err(err).context("acquire plugin pack lock"),
                }
            }

            let build_result = pack_all_first_party_plugins(&root, &cache_dir).await;

            if build_result.is_ok() {
                let _ = fs::write(&ready_marker, b"ok");
            }

            let _ = fs::remove_file(&lock_path);

            build_result?;

            Ok(cache_dir)
        })
        .await?;

    Ok(dir.clone())
}

async fn pack_all_first_party_plugins(root: &Path, out_dir: &Path) -> Result<()> {
    let builder = PluginBuildService::new();
    let npm_cache = out_dir.join(".npm-cache");
    fs::create_dir_all(&npm_cache).context("create npm cache dir")?;

    for rel in FIRST_PARTY_PLUGINS {
        let plugin_dir = root.join(rel);
        let slug = rel.rsplit('/').next().unwrap_or(rel);
        let target_tgz = out_dir.join(format!("canopy-plugin-{slug}.tgz"));

        builder
            .build(&BuildRequest {
                manifest_path: Some(plugin_dir.clone()),
                output: None,
            })
            .await
            .with_context(|| format!("build {rel}"))?;

        let temp_pack_dir = tempfile::tempdir().context("create temp pack dir")?;

        let output = tokio::process::Command::new("npm")
            .args(["pack", "--ignore-scripts", "--silent", "--pack-destination"])
            .arg(temp_pack_dir.path())
            .arg(&plugin_dir)
            .env("NPM_CONFIG_CACHE", &npm_cache)
            .output()
            .await
            .with_context(|| format!("spawn npm pack for {rel}"))?;

        if !output.status.success() {
            anyhow::bail!(
                "npm pack failed for {rel}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }

        let filename = String::from_utf8_lossy(&output.stdout)
            .lines()
            .last()
            .unwrap_or("")
            .trim()
            .to_owned();

        let packed_path = temp_pack_dir.path().join(filename);
        let bytes = fs::read(&packed_path)
            .with_context(|| format!("read packed archive {}", packed_path.display()))?;

        fs::write(&target_tgz, bytes).with_context(|| format!("write {}", target_tgz.display()))?;
    }

    Ok(())
}

/// Builds a minimal in-memory `.tgz` plugin archive with a custom QuickJS server and frontend.
pub fn build_synthetic_plugin_tgz(
    name: &str,
    version: &str,
    server_js: &str,
    frontend_js: &str,
) -> Result<Vec<u8>> {
    let package_json = serde_json::json!({
        "name": name,
        "version": version,
        "description": "Synthetic E2E test plugin",
        "files": ["dist"],
        "canopy": {
            "displayName": name,
            "server": "dist/files/server.js",
            "frontend": "dist/files/frontend.js"
        }
    });

    let pkg_bytes = serde_json::to_vec_pretty(&package_json)?;
    let mut gz = GzEncoder::new(Vec::new(), Compression::default());

    {
        let mut tar = tar::Builder::new(&mut gz);

        append_tar_file(&mut tar, "package/package.json", &pkg_bytes)?;
        append_tar_file(
            &mut tar,
            "package/dist/files/server.js",
            server_js.as_bytes(),
        )?;
        append_tar_file(
            &mut tar,
            "package/dist/files/frontend.js",
            frontend_js.as_bytes(),
        )?;

        tar.finish()?;
    }

    Ok(gz.finish()?)
}

fn append_tar_file<W: std::io::Write>(
    tar: &mut tar::Builder<W>,
    path: &str,
    data: &[u8],
) -> Result<()> {
    let mut header = tar::Header::new_gnu();
    header.set_size(data.len() as u64);
    header.set_mode(0o644);
    header.set_cksum();

    tar.append_data(&mut header, path, data)?;

    Ok(())
}

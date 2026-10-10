//! Startup-only preparation of completed plugin directories. No OCI blob store.
use crate::plugin_store::{
    AssetReader, PluginAsset, PluginMetadata, PluginRepository, PluginRepositoryError,
};
use anyhow::{Context, Result, ensure};
use async_trait::async_trait;
use canopy_plugin_package::{
    Files, MAX_METADATA_BYTES, PluginConfig, archive, digest, digest_hex, file_digest, registry,
    validate_path,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::{
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
use walkdir::WalkDir;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    pub schema: u32,
    pub digest: String,
    pub config: PluginConfig,
    pub files: Files,
    pub last_used: u64,
}

#[derive(Debug)]
struct Plugin {
    pub record: Record,
    pub directory: PathBuf,
    // Hold an exclusive cache lock for the server lifetime.
    _cache_lock: std::fs::File,
}

#[derive(Serialize, Deserialize)]
struct Resolution {
    source: String,
    digest: String,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    ensure!(
        std::fs::symlink_metadata(path)?.is_file(),
        "cache metadata is not a file"
    );
    ensure!(
        std::fs::metadata(path)?.len() <= 8 * MAX_METADATA_BYTES,
        "cache metadata too large"
    );
    Ok(serde_json::from_slice(&std::fs::read(path)?)?)
}

fn atomic_json(path: &Path, value: &impl Serialize) -> Result<()> {
    use std::io::Write;
    let mut temporary = tempfile::NamedTempFile::new_in(path.parent().context("metadata parent")?)?;
    let bytes = serde_json::to_vec(value)?;
    ensure!(
        bytes.len() as u64 <= 8 * MAX_METADATA_BYTES,
        "cache metadata too large"
    );
    temporary.write_all(&bytes)?;
    temporary.as_file().sync_all()?;
    temporary.persist(path).map_err(|error| error.error)?;
    Ok(())
}

fn load_bundle(directory: &Path, expected: &str) -> Result<Record> {
    ensure!(
        std::fs::symlink_metadata(directory)?.is_dir(),
        "cached bundle is not a directory"
    );
    let record: Record = read_json(&directory.join("record.json"))?;
    ensure!(
        record.schema == 1 && record.digest == expected,
        "incomplete or inconsistent cached bundle"
    );
    digest_hex(&record.digest)?;
    record.config.validate()?;
    // Only serve the verified inventory. Inspect every component without following symlinks.
    for (name, file) in &record.files {
        validate_path(name)?;
        let mut path = directory.join("files");
        ensure!(
            std::fs::symlink_metadata(&path)?.is_dir(),
            "missing cached files directory"
        );
        for part in name.split('/') {
            path.push(part);
            let metadata = std::fs::symlink_metadata(&path)?;
            ensure!(
                !metadata.file_type().is_symlink(),
                "symlink in cached bundle"
            );
        }
        let metadata = std::fs::symlink_metadata(&path)?;
        ensure!(
            metadata.is_file() && metadata.len() == file.size && file_digest(&path)? == file.digest,
            "cached asset is corrupt: {name}"
        );
    }
    ensure!(
        record.files.contains_key("index.html")
            && record.files.contains_key(&record.config.entrypoint.module)
            && record.files.contains_key(&record.config.entrypoint.wasm),
        "cached entrypoint missing"
    );
    Ok(record)
}

fn directory_size(path: &Path) -> Result<u64> {
    let mut total = 0u64;
    for entry in WalkDir::new(path).follow_links(false) {
        let entry = entry?;
        ensure!(
            !entry.file_type().is_symlink(),
            "symlink in cache directory"
        );
        if entry.file_type().is_file() {
            total = total
                .checked_add(entry.metadata()?.len())
                .context("cache size overflow")?;
        }
    }
    Ok(total)
}

fn enforce_budget(bundles: &Path, active: &Path, max: u64) -> Result<()> {
    let active_size = directory_size(active)?;
    ensure!(
        active_size <= max,
        "root plugin cannot fit within plugin_cache.max_bytes"
    );
    let mut total = active_size;
    let mut inactive = Vec::new();
    for entry in std::fs::read_dir(bundles)? {
        let path = entry?.path();
        if path == active {
            continue;
        }
        ensure!(
            std::fs::symlink_metadata(&path)?.is_dir(),
            "unexpected cache entry"
        );
        let size = directory_size(&path)?;
        let record: Record = read_json(&path.join("record.json"))?;
        total = total.checked_add(size).context("cache size overflow")?;
        inactive.push((record.last_used, path, size));
    }
    inactive.sort_by_key(|entry| entry.0);
    for (_, path, size) in inactive {
        if total <= max {
            break;
        }
        std::fs::remove_dir_all(&path).context("evict inactive plugin bundle")?;
        total -= size;
    }
    Ok(())
}

fn reject_conflict(bundles: &Path, candidate: &Record) -> Result<()> {
    for entry in std::fs::read_dir(bundles)? {
        let record: Record = read_json(&entry?.path().join("record.json"))?;
        ensure!(
            record.config.name != candidate.config.name
                || record.config.version != candidate.config.version
                || record.digest == candidate.digest,
            "plugin {}@{} changed digest; publish a new version",
            candidate.config.name,
            candidate.config.version
        );
    }
    Ok(())
}

async fn prepare(config: &PluginCacheConfig) -> Result<Plugin> {
    let root = &config.directory;
    std::fs::create_dir_all(root)?;
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(root.join("cache.lock"))?;
    fs2::FileExt::try_lock_exclusive(&lock)
        .context("plugin cache is already owned by another server process")?;
    let bundles = root.join("bundles");
    let staging = root.join("staging");
    let references = root.join("references");
    for path in [&bundles, &staging, &references] {
        std::fs::create_dir_all(path)?;
    }
    // Exclusive ownership makes cleanup of abandoned preparations safe after a crash.
    for entry in std::fs::read_dir(&staging)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            std::fs::remove_dir_all(entry.path())?;
        } else {
            std::fs::remove_file(entry.path())?;
        }
    }
    let reference_path = references.join(format!(
        "{}.json",
        digest_hex(&digest(config.root_plugin.as_bytes()))?
    ));
    let source = registry::reference(&config.root_plugin)?;
    let client = registry::client(config.http_hosts.clone());
    let resolved = registry::resolve(&client, &source).await;
    let result: Result<(String, Record, PathBuf)> = async {
        let (resolved_digest, manifest) = resolved?;
        let directory = bundles.join(digest_hex(&resolved_digest)?);
        let record = if directory.exists() {
            load_bundle(&directory, &resolved_digest)?
        } else {
            let temporary = tempfile::tempdir_in(&staging)?;
            let pinned = registry::pinned(&source, &resolved_digest)?;
            let plugin_config =
                registry::download(&client, &pinned, &manifest, temporary.path()).await?;
            let files = archive::extract(
                &temporary.path().join("assets.tar.gz"),
                &temporary.path().join("files"),
                &plugin_config,
                config.max_bytes,
            )?;
            let record = Record {
                schema: 1,
                digest: resolved_digest.clone(),
                config: plugin_config,
                files,
                last_used: now(),
            };
            reject_conflict(&bundles, &record)?;
            // Downloaded metadata/archive never enter the completed bundle.
            std::fs::remove_file(temporary.path().join("assets.tar.gz"))?;
            std::fs::remove_file(temporary.path().join("config.json"))?;
            atomic_json(&temporary.path().join("record.json"), &record)?;
            ensure!(
                directory_size(temporary.path())? <= config.max_bytes,
                "root plugin cannot fit within plugin_cache.max_bytes"
            );
            std::fs::rename(temporary.path(), &directory)?;
            record
        };
        Ok((resolved_digest, record, directory))
    }
    .await;
    let (resolved_digest, mut record, directory) = match result {
        Ok(prepared) => prepared,
        Err(error) if registry::is_transport(&error) => {
            let resolution: Resolution = read_json(&reference_path)
                .context("registry unavailable and no cached root resolution exists")?;
            ensure!(
                resolution.source == config.root_plugin,
                "cached reference mismatch"
            );
            if let Some(expected) = source.digest() {
                ensure!(expected == resolution.digest, "cached root digest mismatch");
            }
            let directory = bundles.join(digest_hex(&resolution.digest)?);
            let record = load_bundle(&directory, &resolution.digest)
                .context("registry unavailable and cached root is incomplete")?;
            tracing::warn!(%error, digest = %resolution.digest, "registry transport unavailable; using completed cached root");
            (resolution.digest, record, directory)
        }
        Err(error) => return Err(error).context("prepare root plugin"),
    };
    record.last_used = now();
    atomic_json(&directory.join("record.json"), &record)?;
    enforce_budget(&bundles, &directory, config.max_bytes)?;
    atomic_json(
        &reference_path,
        &Resolution {
            source: config.root_plugin.clone(),
            digest: resolved_digest,
        },
    )?;
    // Evicted bundles cannot be used for fallback; remove their reference records too.
    for entry in std::fs::read_dir(&references)? {
        let path = entry?.path();
        let resolution: Resolution = read_json(&path)?;
        if !bundles.join(digest_hex(&resolution.digest)?).is_dir() {
            std::fs::remove_file(path)?;
        }
    }
    tracing::info!(name = %record.config.name, version = %record.config.version, digest = %record.digest, "root plugin ready");
    Ok(Plugin {
        record,
        directory,
        _cache_lock: lock,
    })
}

/// Storage settings for resolving and caching one configured root plugin.
#[derive(Clone, Debug)]
pub struct PluginCacheConfig {
    pub root_plugin: String,
    pub http_hosts: Vec<String>,
    pub directory: PathBuf,
    pub max_bytes: u64,
}

/// Clones share the verified bundle and its exclusive cache lock.
#[derive(Clone, Debug)]
pub struct CachedPluginRepository {
    plugin: Arc<Plugin>,
}

impl CachedPluginRepository {
    pub async fn connect(config: &PluginCacheConfig) -> Result<Self, PluginRepositoryError> {
        Ok(Self {
            plugin: Arc::new(
                prepare(config)
                    .await
                    .map_err(PluginRepositoryError::EngineError)?,
            ),
        })
    }

    fn metadata(&self) -> PluginMetadata {
        let record = &self.plugin.record;
        PluginMetadata {
            name: record.config.name.clone(),
            version: record.config.version.clone(),
            digest: record.digest.clone(),
            asset_base_path: record.config.asset_base_path.clone(),
        }
    }
}

#[async_trait]
impl PluginRepository for CachedPluginRepository {
    async fn root(&self) -> Result<PluginMetadata, PluginRepositoryError> {
        Ok(self.metadata())
    }

    async fn asset(
        &self,
        name: &str,
        version: &str,
        path: &str,
    ) -> Result<Option<PluginAsset>, PluginRepositoryError> {
        let plugin = &self.plugin.record;
        if plugin.config.name != name
            || plugin.config.version != version
            || validate_path(path).is_err()
        {
            return Ok(None);
        }
        Ok(plugin.files.get(path).map(|file| PluginAsset {
            plugin: self.metadata(),
            path: path.to_owned(),
            size: file.size,
            digest: file.digest.clone(),
        }))
    }

    async fn open(
        &self,
        name: &str,
        version: &str,
        path: &str,
    ) -> Result<Option<AssetReader>, PluginRepositoryError> {
        if self.asset(name, version, path).await?.is_none() {
            return Ok(None);
        }
        let file = tokio::fs::File::open(self.plugin.directory.join("files").join(path))
            .await
            .map_err(|error| PluginRepositoryError::EngineError(error.into()))?;
        Ok(Some(Box::pin(file)))
    }
}

#[cfg(test)]
mod tests;

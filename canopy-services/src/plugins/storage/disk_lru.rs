use std::{
    collections::HashMap,
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::SystemTime,
};

use async_trait::async_trait;
use canopy_protocol::{PluginDigest, PluginFilePath};
use tempfile::TempDir;
use tokio::{
    fs::File,
    io::{AsyncRead, AsyncWriteExt},
    sync::OnceCell,
};
use tracing::warn;

use super::{PluginCacheStorage, PluginCacheStorageError, WriteTransaction};

/// Default maximum uncompressed size of the local plugin disk cache (1 GiB).
pub const DEFAULT_MAX_CACHE_BYTES: u64 = 1024 * 1024 * 1024;

static TRASH_SEQUENCE: AtomicU64 = AtomicU64::new(0);

impl From<std::io::Error> for PluginCacheStorageError {
    fn from(value: std::io::Error) -> Self {
        Self::EngineError(value.into())
    }
}

#[derive(Debug, Clone, Copy)]
struct CacheEntry {
    size_bytes: u64,
    last_used: u64,
}

#[derive(Default)]
struct LruIndex {
    entries: HashMap<PluginDigest, CacheEntry>,
    total_bytes: u64,
    clock: u64,
}

impl LruIndex {
    fn next_tick(&mut self) -> u64 {
        self.clock = self.clock.saturating_add(1);

        self.clock
    }

    fn touch(&mut self, digest: &PluginDigest) {
        if let Some(entry) = self.entries.get_mut(digest) {
            self.clock = self.clock.saturating_add(1);
            entry.last_used = self.clock;
        }
    }

    fn record(&mut self, digest: PluginDigest, size_bytes: u64) {
        let tick = self.next_tick();

        if let Some(previous) = self.entries.insert(
            digest,
            CacheEntry {
                size_bytes,
                last_used: tick,
            },
        ) {
            self.total_bytes = self.total_bytes.saturating_sub(previous.size_bytes);
        }

        self.total_bytes = self.total_bytes.saturating_add(size_bytes);
    }

    fn remove(&mut self, digest: &PluginDigest) {
        if let Some(removed) = self.entries.remove(digest) {
            self.total_bytes = self.total_bytes.saturating_sub(removed.size_bytes);
        }
    }

    fn pop_evictions(
        &mut self,
        max_bytes: u64,
        protected: Option<&PluginDigest>,
    ) -> Vec<PluginDigest> {
        let mut evicted = Vec::new();

        while self.total_bytes > max_bytes {
            let victim = self
                .entries
                .iter()
                .filter(|(digest, _)| protected != Some(*digest))
                .min_by_key(|(_, entry)| entry.last_used)
                .map(|(digest, _)| digest.clone());

            let Some(victim) = victim else {
                break;
            };

            self.remove(&victim);
            evicted.push(victim);
        }

        evicted
    }
}

struct DiskCacheState {
    root_dir: PathBuf,
    max_bytes: u64,
    initialized: OnceCell<()>,
    index: Mutex<LruIndex>,
}

impl DiskCacheState {
    fn data_dir(&self) -> PathBuf {
        self.root_dir.join("data")
    }

    fn staging_dir(&self) -> PathBuf {
        self.root_dir.join("staging")
    }

    fn trash_dir(&self) -> PathBuf {
        self.root_dir.join("trash")
    }

    fn plugin_dir(&self, digest: &PluginDigest) -> PathBuf {
        self.data_dir().join(digest.as_str())
    }

    fn trash_plugin_dir(&self, digest: &PluginDigest) -> PathBuf {
        let sequence = TRASH_SEQUENCE.fetch_add(1, Ordering::Relaxed);

        self.trash_dir().join(format!(
            "{}-{}-{sequence}",
            digest.as_str(),
            std::process::id()
        ))
    }

    fn file_path(&self, digest: &PluginDigest, path: &PluginFilePath) -> PathBuf {
        self.plugin_dir(digest).join(path)
    }

    async fn ensure_initialized(&self) -> Result<(), PluginCacheStorageError> {
        self.initialized
            .get_or_try_init(|| async {
                self.empty_trash().await?;
                self.sweep_staging().await?;

                let data_dir = self.data_dir();

                if tokio::fs::try_exists(&data_dir).await? {
                    let scanned =
                        tokio::task::spawn_blocking(move || scan_existing_entries(&data_dir))
                            .await
                            .map_err(|error| {
                                PluginCacheStorageError::EngineError(error.into())
                            })??;

                    {
                        let mut index = self.index.lock().expect("plugin cache LRU lock poisoned");

                        for (digest, size_bytes) in scanned {
                            index.record(digest, size_bytes);
                        }
                    }

                    self.evict_excess(None).await?;
                }

                Ok(())
            })
            .await
            .map(|_| ())
    }

    async fn sweep_staging(&self) -> Result<(), PluginCacheStorageError> {
        let staging = self.staging_dir();

        if !tokio::fs::try_exists(&staging).await? {
            return Ok(());
        }

        let mut entries = tokio::fs::read_dir(&staging).await?;

        while let Some(entry) = entries.next_entry().await? {
            let path = entry.path();

            if entry.file_type().await?.is_dir() {
                let _ = tokio::fs::remove_dir_all(&path)
                    .await
                    .inspect_err(|error| warn!(?error, ?path, "failed to clean staging directory"));
            } else {
                let _ = tokio::fs::remove_file(&path)
                    .await
                    .inspect_err(|error| warn!(?error, ?path, "failed to clean staging file"));
            }
        }

        Ok(())
    }

    async fn empty_trash(&self) -> Result<(), PluginCacheStorageError> {
        let trash = self.trash_dir();

        if !tokio::fs::try_exists(&trash).await? {
            return Ok(());
        }

        let mut deleted_plugins = tokio::fs::read_dir(&trash).await?;

        while let Some(entry) = deleted_plugins.next_entry().await? {
            if !entry.file_type().await?.is_dir() {
                warn!(?entry, "found unexpected item in trash");

                continue;
            }

            let _ = tokio::fs::remove_dir_all(entry.path())
                .await
                .inspect_err(|e| warn!(?e, "failed to delete plugin in trash"));
        }

        Ok(())
    }

    async fn remove_dir_via_trash(
        &self,
        digest: &PluginDigest,
    ) -> Result<(), PluginCacheStorageError> {
        let source = self.plugin_dir(digest);
        let trash = self.trash_dir();

        tokio::fs::create_dir_all(&trash).await?;

        match tokio::fs::rename(&source, self.trash_plugin_dir(digest)).await {
            Ok(()) => self.empty_trash().await,
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error.into()),
        }
    }

    async fn evict_excess(
        &self,
        protected: Option<&PluginDigest>,
    ) -> Result<(), PluginCacheStorageError> {
        let victims = {
            let mut index = self.index.lock().expect("plugin cache LRU lock poisoned");

            index.pop_evictions(self.max_bytes, protected)
        };

        for victim in victims {
            self.remove_dir_via_trash(&victim).await?;
        }

        Ok(())
    }
}

/// Local bounded LRU disk store for unpacked plugin bundles indexed by content digest.
pub struct DiskBackedPluginStorage {
    state: Arc<DiskCacheState>,
}

impl DiskBackedPluginStorage {
    pub fn new(root_dir: PathBuf, max_bytes: u64) -> Self {
        Self {
            state: Arc::new(DiskCacheState {
                root_dir,
                max_bytes,
                initialized: OnceCell::new(),
                index: Mutex::new(LruIndex::default()),
            }),
        }
    }

    pub fn data_dir(&self) -> PathBuf {
        self.state.data_dir()
    }

    pub fn staging_dir(&self) -> PathBuf {
        self.state.staging_dir()
    }

    pub fn plugin_dir(&self, digest: &PluginDigest) -> PathBuf {
        self.state.plugin_dir(digest)
    }

    pub fn trash_plugin_dir(&self, digest: &PluginDigest) -> PathBuf {
        self.state.trash_plugin_dir(digest)
    }

    pub fn file_path(&self, digest: &PluginDigest, path: &PluginFilePath) -> PathBuf {
        self.state.file_path(digest, path)
    }

    pub fn trash_dir(&self) -> PathBuf {
        self.state.trash_dir()
    }

    pub async fn empty_trash(&self) -> Result<(), PluginCacheStorageError> {
        self.state.empty_trash().await
    }
}

#[async_trait]
impl PluginCacheStorage for DiskBackedPluginStorage {
    type Writer = TempFileTransactionWriter;

    async fn start_write(
        &self,
        digest: &PluginDigest,
    ) -> Result<Self::Writer, PluginCacheStorageError> {
        self.state.ensure_initialized().await?;

        let staging = self.state.staging_dir();

        tokio::fs::create_dir_all(&staging).await?;

        let temp_dir = tempfile::tempdir_in(&staging)?;

        Ok(TempFileTransactionWriter {
            state: Arc::clone(&self.state),
            digest: digest.clone(),
            temp_dir,
            destination: self.state.plugin_dir(digest),
            written_bytes: AtomicU64::new(0),
        })
    }

    async fn has(&self, digest: &PluginDigest) -> Result<bool, PluginCacheStorageError> {
        self.state.ensure_initialized().await?;

        let exists = tokio::fs::try_exists(self.state.plugin_dir(digest)).await?;

        {
            let mut index = self
                .state
                .index
                .lock()
                .expect("plugin cache LRU lock poisoned");

            if exists {
                index.touch(digest);
            } else {
                index.remove(digest);
            }
        }

        Ok(exists)
    }

    async fn open(
        &self,
        digest: &PluginDigest,
        path: &PluginFilePath,
    ) -> Result<Option<Box<dyn AsyncRead + Send + Unpin>>, PluginCacheStorageError> {
        self.state.ensure_initialized().await?;

        match File::open(self.state.file_path(digest, path)).await {
            Ok(file) => {
                self.state
                    .index
                    .lock()
                    .expect("plugin cache LRU lock poisoned")
                    .touch(digest);

                Ok(Some(Box::new(file) as Box<dyn AsyncRead + Send + Unpin>))
            }
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    async fn delete(&self, digest: &PluginDigest) -> Result<(), PluginCacheStorageError> {
        self.state.ensure_initialized().await?;

        self.state
            .index
            .lock()
            .expect("plugin cache LRU lock poisoned")
            .remove(digest);

        self.state.remove_dir_via_trash(digest).await
    }
}

pub struct TempFileTransactionWriter {
    state: Arc<DiskCacheState>,
    digest: PluginDigest,
    temp_dir: TempDir,
    destination: PathBuf,
    written_bytes: AtomicU64,
}

#[async_trait]
impl WriteTransaction for TempFileTransactionWriter {
    async fn write<R: tokio::io::AsyncRead + Send + Unpin>(
        &self,
        mut data: R,
        path: &PluginFilePath,
    ) -> Result<(), PluginCacheStorageError> {
        let write_path = self.temp_dir.path().join(path);

        if let Some(parent) = write_path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }

        let mut file = File::create(write_path).await?;
        let copied = tokio::io::copy(&mut data, &mut file).await?;

        file.flush().await?;

        self.written_bytes.fetch_add(copied, Ordering::Relaxed);

        Ok(())
    }

    async fn abort(self) {}

    async fn commit(self) -> Result<(), PluginCacheStorageError> {
        if let Some(parent) = self.destination.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }

        match tokio::fs::rename(self.temp_dir.path(), &self.destination).await {
            Ok(()) => {
                let _ = self.temp_dir.keep();
            }
            Err(_)
                if tokio::fs::try_exists(&self.destination)
                    .await
                    .unwrap_or(false) => {}
            Err(error) => return Err(error.into()),
        }

        let size_bytes = self.written_bytes.load(Ordering::Relaxed);

        self.state
            .index
            .lock()
            .expect("plugin cache LRU lock poisoned")
            .record(self.digest.clone(), size_bytes);

        self.state.evict_excess(Some(&self.digest)).await?;

        Ok(())
    }
}

fn scan_existing_entries(data_dir: &Path) -> std::io::Result<Vec<(PluginDigest, u64)>> {
    let mut found: Vec<(SystemTime, PluginDigest, u64)> = Vec::new();

    for entry in std::fs::read_dir(data_dir)? {
        let entry = entry?;

        if !entry.file_type()?.is_dir() {
            continue;
        }

        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };

        let Ok(digest) = PluginDigest::new(name) else {
            continue;
        };

        let modified = entry
            .metadata()
            .and_then(|meta| meta.modified())
            .unwrap_or(SystemTime::UNIX_EPOCH);

        let size_bytes = directory_size(&entry.path())?;

        found.push((modified, digest, size_bytes));
    }

    found.sort_by_key(|(modified, _, _)| *modified);

    Ok(found
        .into_iter()
        .map(|(_, digest, size_bytes)| (digest, size_bytes))
        .collect())
}

fn directory_size(root: &Path) -> std::io::Result<u64> {
    let mut total: u64 = 0;
    let mut stack = vec![root.to_path_buf()];

    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir)? {
            let entry = entry?;
            let metadata = entry.metadata()?;

            if metadata.is_dir() {
                stack.push(entry.path());
            } else if metadata.is_file() {
                total = total.saturating_add(metadata.len());
            }
        }
    }

    Ok(total)
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use tokio::io::AsyncReadExt;

    use super::*;

    async fn write_bundle(
        storage: &DiskBackedPluginStorage,
        digest: &PluginDigest,
        payload: &[u8],
    ) {
        let tx = storage.start_write(digest).await.unwrap();

        tx.write(
            Cursor::new(payload.to_vec()),
            &PluginFilePath::frontend_script(),
        )
        .await
        .unwrap();

        tx.commit().await.unwrap();
    }

    #[tokio::test]
    async fn evicts_least_recently_used_bundles_to_stay_within_max_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let storage = DiskBackedPluginStorage::new(dir.path().to_path_buf(), 200);

        let digest_a = PluginDigest::new("a".repeat(64)).unwrap();
        let digest_b = PluginDigest::new("b".repeat(64)).unwrap();
        let digest_c = PluginDigest::new("c".repeat(64)).unwrap();

        write_bundle(&storage, &digest_a, &vec![b'a'; 100]).await;
        write_bundle(&storage, &digest_b, &vec![b'b'; 100]).await;

        assert!(storage.has(&digest_a).await.unwrap());
        assert!(storage.has(&digest_b).await.unwrap());

        let mut reader = storage
            .open(&digest_a, &PluginFilePath::frontend_script())
            .await
            .unwrap()
            .unwrap();

        let mut content = Vec::new();
        reader.read_to_end(&mut content).await.unwrap();

        assert_eq!(content.len(), 100);

        write_bundle(&storage, &digest_c, &vec![b'c'; 100]).await;

        assert!(storage.has(&digest_a).await.unwrap());
        assert!(!storage.has(&digest_b).await.unwrap());
        assert!(storage.has(&digest_c).await.unwrap());
    }

    #[tokio::test]
    async fn hydrates_existing_disk_entries_and_enforces_bound_on_restart() {
        let dir = tempfile::tempdir().unwrap();
        let digest_a = PluginDigest::new("1".repeat(64)).unwrap();
        let digest_b = PluginDigest::new("2".repeat(64)).unwrap();
        let digest_c = PluginDigest::new("3".repeat(64)).unwrap();

        {
            let first = DiskBackedPluginStorage::new(dir.path().to_path_buf(), 1024);

            write_bundle(&first, &digest_a, &vec![b'a'; 100]).await;
            write_bundle(&first, &digest_b, &vec![b'b'; 100]).await;
        }

        let reopened = DiskBackedPluginStorage::new(dir.path().to_path_buf(), 150);

        write_bundle(&reopened, &digest_c, &vec![b'c'; 100]).await;

        let remaining = [
            reopened.has(&digest_a).await.unwrap(),
            reopened.has(&digest_b).await.unwrap(),
            reopened.has(&digest_c).await.unwrap(),
        ]
        .into_iter()
        .filter(|present| *present)
        .count();

        assert_eq!(remaining, 1);
        assert!(reopened.has(&digest_c).await.unwrap());
    }

    #[tokio::test]
    async fn keeps_newly_committed_bundle_even_if_larger_than_max_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let storage = DiskBackedPluginStorage::new(dir.path().to_path_buf(), 50);
        let digest = PluginDigest::new("d".repeat(64)).unwrap();

        write_bundle(&storage, &digest, &vec![b'd'; 128]).await;

        assert!(storage.has(&digest).await.unwrap());
    }
}

use std::{
    future::Future,
    io::Cursor,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    task::{Context, Waker},
    time::Duration,
};

use canopy_plugin_registry::{
    FileStream, MockPluginSource, PluginConfig, PluginData, PluginIdentity, PluginSourceError,
};
use futures::{StreamExt, stream};

use crate::{
    MockPluginStorage, MockWriteTransaction, PluginCache, PluginCacheError,
    PluginCacheStorageError, ReadThroughCache,
};

const PLUGIN_NAME: &str = "tom_leavy/example";
const PLUGIN_VERSION: &str = "1.0.0";
const FILE_A: &str = "index.html";
const CONTENT_A: &[u8] = b"<html>example</html>";
const FILE_B: &str = "plugin.wasm";
const CONTENT_B: &[u8] = b"\0asm";

const PLUGIN_FILES: &[(&str, &[u8])] = &[(FILE_A, CONTENT_A), (FILE_B, CONTENT_B)];

fn identity() -> PluginIdentity {
    PluginIdentity {
        name: PLUGIN_NAME.parse().unwrap(),
        version: PLUGIN_VERSION.parse().unwrap(),
    }
}

fn file_stream(path: &str, contents: &[u8]) -> FileStream {
    FileStream {
        path: path.parse().unwrap(),
        size: contents.len() as u64,
        reader: Box::new(Cursor::new(contents.to_vec())),
    }
}

fn plugin_data(files: &[(&str, &[u8])]) -> PluginData {
    let streams: Vec<Result<FileStream, PluginSourceError>> = files
        .iter()
        .map(|(path, contents)| Ok(file_stream(path, contents)))
        .collect();

    PluginData {
        config: PluginConfig {},
        files: stream::iter(streams).boxed(),
    }
}

/// Commits and failures of the mock storage, shared with its expectations.
#[derive(Default)]
struct StorageState {
    committed: AtomicBool,
    fail_write: AtomicBool,
    fail_commit: AtomicBool,
    starts: AtomicUsize,
    commits: AtomicUsize,
    written: Mutex<Vec<PathBuf>>,
}

fn storage(state: Arc<StorageState>) -> MockPluginStorage {
    let mut mock = MockPluginStorage::new();

    let has_state = Arc::clone(&state);
    mock.expect_has()
        .returning(move |_| Ok(has_state.committed.load(Ordering::SeqCst)));

    let open_state = Arc::clone(&state);
    mock.expect_open().returning(move |_, path| {
        if !open_state.committed.load(Ordering::SeqCst) {
            return Ok(None);
        }

        let file = PLUGIN_FILES
            .iter()
            .find(|(name, _)| Path::new(name) == path)
            .map(|(_, contents)| Cursor::new(contents.to_vec()));

        Ok(file)
    });

    let start_state = Arc::clone(&state);
    mock.expect_start_write().returning(move |_| {
        start_state.starts.fetch_add(1, Ordering::SeqCst);

        let mut transaction = MockWriteTransaction::new();

        let write_state = Arc::clone(&start_state);
        transaction.expect_write().returning(move |_, path| {
            if write_state.fail_write.load(Ordering::SeqCst) {
                return Err(PluginCacheStorageError::EngineError(anyhow::anyhow!(
                    "test write failure"
                )));
            }

            write_state
                .written
                .lock()
                .expect("written paths poisoned")
                .push(path.to_owned());

            Ok(())
        });

        let commit_state = Arc::clone(&start_state);
        transaction.expect_commit().returning(move || {
            commit_state.commits.fetch_add(1, Ordering::SeqCst);

            if commit_state.fail_commit.load(Ordering::SeqCst) {
                return Err(PluginCacheStorageError::EngineError(anyhow::anyhow!(
                    "test commit failure"
                )));
            }

            commit_state.committed.store(true, Ordering::SeqCst);

            Ok(())
        });

        Ok(transaction)
    });

    mock
}

async fn bounded<F: Future>(future: F) -> F::Output {
    tokio::time::timeout(Duration::from_secs(5), future)
        .await
        .expect("the operation should complete in time")
}

#[tokio::test]
async fn open_returns_cached_files_without_fetching() {
    let state = Arc::new(StorageState::default());
    state.committed.store(true, Ordering::SeqCst);
    let cache = ReadThroughCache::new(MockPluginSource::new(), storage(state));
    let plugin = identity();

    let reader = bounded(cache.open(&plugin, Path::new(FILE_A)))
        .await
        .expect("open should succeed")
        .expect("the file should exist");

    assert_eq!(reader.into_inner().as_slice(), CONTENT_A);

    assert!(
        bounded(cache.open(&plugin, Path::new("missing.html")))
            .await
            .expect("open should succeed")
            .is_none()
    );
}

#[tokio::test]
async fn open_fetches_writes_and_commits_a_missing_plugin() {
    let mut source = MockPluginSource::new();
    source
        .expect_fetch()
        .times(1)
        .returning(|_| Ok(plugin_data(PLUGIN_FILES)));

    let state = Arc::new(StorageState::default());
    let cache = ReadThroughCache::new(source, storage(Arc::clone(&state)));
    let plugin = identity();

    let reader = bounded(cache.open(&plugin, Path::new(FILE_A)))
        .await
        .expect("open should succeed")
        .expect("the file should exist");

    assert_eq!(reader.into_inner().as_slice(), CONTENT_A);
    assert_eq!(state.starts.load(Ordering::SeqCst), 1);
    assert_eq!(state.commits.load(Ordering::SeqCst), 1);

    assert_eq!(
        state.written.lock().unwrap().clone(),
        vec![PathBuf::from(FILE_A), PathBuf::from(FILE_B)]
    );

    // A later open is served from the cache without refetching.
    let reader = bounded(cache.open(&plugin, Path::new(FILE_B)))
        .await
        .expect("open should succeed")
        .expect("the file should exist");

    assert_eq!(reader.into_inner().as_slice(), CONTENT_B);
}

#[tokio::test]
async fn concurrent_opens_share_a_single_fill() {
    let mut source = MockPluginSource::new();
    source
        .expect_fetch()
        .times(1)
        .returning(|_| Ok(plugin_data(PLUGIN_FILES)));

    let state = Arc::new(StorageState::default());
    let cache = ReadThroughCache::new(source, storage(Arc::clone(&state)));
    let plugin = identity();

    let (first, second) = bounded(async {
        tokio::join!(
            cache.open(&plugin, Path::new(FILE_A)),
            cache.open(&plugin, Path::new(FILE_B))
        )
    })
    .await;

    let first = first
        .expect("open should succeed")
        .expect("the file should exist");

    let second = second
        .expect("open should succeed")
        .expect("the file should exist");

    assert_eq!(first.into_inner().as_slice(), CONTENT_A);
    assert_eq!(second.into_inner().as_slice(), CONTENT_B);
    assert_eq!(state.starts.load(Ordering::SeqCst), 1);
    assert_eq!(state.commits.load(Ordering::SeqCst), 1);

    assert_eq!(
        state.written.lock().unwrap().clone(),
        vec![PathBuf::from(FILE_A), PathBuf::from(FILE_B)]
    );
}

#[tokio::test]
async fn dropping_an_open_does_not_cancel_its_fill() {
    let fetch_started = Arc::new(AtomicBool::new(false));
    let started = Arc::clone(&fetch_started);
    let mut source = MockPluginSource::new();
    source.expect_fetch().times(1).returning(move |_| {
        started.store(true, Ordering::SeqCst);

        Ok(plugin_data(PLUGIN_FILES))
    });

    let state = Arc::new(StorageState::default());
    let cache = ReadThroughCache::new(source, storage(Arc::clone(&state)));
    let plugin = identity();

    // Drive the open until the fill has started, then drop it.
    let mut open = Box::pin(cache.open(&plugin, Path::new(FILE_A)));
    let waker = Waker::noop();
    let mut context = Context::from_waker(&waker);
    loop {
        if fetch_started.load(Ordering::SeqCst) {
            break;
        }

        assert!(open.as_mut().poll(&mut context).is_pending());
        tokio::task::yield_now().await;
    }
    drop(open);

    // The fill keeps running and a new open reads the committed plugin.
    let reader = bounded(cache.open(&plugin, Path::new(FILE_A)))
        .await
        .expect("open should succeed")
        .expect("the file should exist");

    assert_eq!(reader.into_inner().as_slice(), CONTENT_A);
    assert_eq!(state.commits.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn the_fill_rechecks_storage_before_fetching() {
    let has_calls = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&has_calls);
    let mut storage = MockPluginStorage::new();
    storage
        .expect_has()
        .returning(move |_| Ok(counter.fetch_add(1, Ordering::SeqCst) > 0));

    storage
        .expect_open()
        .returning(|_, _| Ok(Some(Cursor::new(CONTENT_A.to_vec()))));

    let cache = ReadThroughCache::new(MockPluginSource::new(), storage);

    let reader = bounded(cache.open(&identity(), Path::new(FILE_A)))
        .await
        .expect("open should succeed")
        .expect("the file should exist");

    assert_eq!(reader.into_inner().as_slice(), CONTENT_A);

    // The caller's check missed and the fill's recheck hit, so no fetch ran.
    assert_eq!(has_calls.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn a_source_error_is_shared_and_a_later_open_retries() {
    let mut source = MockPluginSource::new();
    source
        .expect_fetch()
        .times(1)
        .returning(|_| Err(PluginSourceError::PluginUnavailable));

    source
        .expect_fetch()
        .returning(|_| Ok(plugin_data(PLUGIN_FILES)));

    let state = Arc::new(StorageState::default());
    let cache = ReadThroughCache::new(source, storage(Arc::clone(&state)));
    let plugin = identity();

    let (first, second) = bounded(async {
        tokio::join!(
            cache.open(&plugin, Path::new(FILE_A)),
            cache.open(&plugin, Path::new(FILE_B))
        )
    })
    .await;

    assert!(matches!(first, Err(PluginCacheError::PluginUnavailable)));
    assert!(matches!(second, Err(PluginCacheError::PluginUnavailable)));
    assert_eq!(state.starts.load(Ordering::SeqCst), 0);

    let reader = bounded(cache.open(&plugin, Path::new(FILE_A)))
        .await
        .expect("open should succeed")
        .expect("the file should exist");

    assert_eq!(reader.into_inner().as_slice(), CONTENT_A);
    assert_eq!(state.commits.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_write_failure_fails_the_fill_and_a_later_open_retries() {
    let mut source = MockPluginSource::new();
    source
        .expect_fetch()
        .returning(|_| Ok(plugin_data(PLUGIN_FILES)));

    let state = Arc::new(StorageState::default());
    state.fail_write.store(true, Ordering::SeqCst);
    let cache = ReadThroughCache::new(source, storage(Arc::clone(&state)));
    let plugin = identity();

    let error = bounded(cache.open(&plugin, Path::new(FILE_A)))
        .await
        .expect_err("open should fail");

    assert!(error.to_string().contains("test write failure"));
    assert_eq!(state.starts.load(Ordering::SeqCst), 1);
    assert_eq!(state.commits.load(Ordering::SeqCst), 0);
    assert!(state.written.lock().unwrap().is_empty());

    state.fail_write.store(false, Ordering::SeqCst);

    let reader = bounded(cache.open(&plugin, Path::new(FILE_A)))
        .await
        .expect("open should succeed")
        .expect("the file should exist");

    assert_eq!(reader.into_inner().as_slice(), CONTENT_A);
    assert_eq!(state.starts.load(Ordering::SeqCst), 2);
    assert_eq!(state.commits.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_commit_failure_fails_the_fill_and_a_later_open_retries() {
    let mut source = MockPluginSource::new();
    source
        .expect_fetch()
        .returning(|_| Ok(plugin_data(PLUGIN_FILES)));

    let state = Arc::new(StorageState::default());
    state.fail_commit.store(true, Ordering::SeqCst);
    let cache = ReadThroughCache::new(source, storage(Arc::clone(&state)));
    let plugin = identity();

    let error = bounded(cache.open(&plugin, Path::new(FILE_A)))
        .await
        .expect_err("open should fail");

    assert!(error.to_string().contains("test commit failure"));
    assert_eq!(state.starts.load(Ordering::SeqCst), 1);
    assert_eq!(state.commits.load(Ordering::SeqCst), 1);
    assert!(!state.committed.load(Ordering::SeqCst));

    state.fail_commit.store(false, Ordering::SeqCst);

    let reader = bounded(cache.open(&plugin, Path::new(FILE_A)))
        .await
        .expect("open should succeed")
        .expect("the file should exist");

    assert_eq!(reader.into_inner().as_slice(), CONTENT_A);
    assert_eq!(state.commits.load(Ordering::SeqCst), 2);
    assert!(state.committed.load(Ordering::SeqCst));
}

#[tokio::test]
async fn a_file_stream_error_fails_the_fill_before_commit() {
    let mut source = MockPluginSource::new();
    source.expect_fetch().times(1).returning(|_| {
        let files = stream::iter(vec![
            Ok(file_stream(FILE_A, CONTENT_A)),
            Err(PluginSourceError::InvalidPluginPackageContents),
        ])
        .boxed();

        Ok(PluginData {
            config: PluginConfig {},
            files,
        })
    });

    let state = Arc::new(StorageState::default());
    let cache = ReadThroughCache::new(source, storage(Arc::clone(&state)));

    let error = bounded(cache.open(&identity(), Path::new(FILE_A)))
        .await
        .expect_err("open should fail");

    assert!(error.to_string().contains("invalid package contents"));
    assert_eq!(state.starts.load(Ordering::SeqCst), 1);
    assert_eq!(state.commits.load(Ordering::SeqCst), 0);

    assert_eq!(
        state.written.lock().unwrap().clone(),
        vec![PathBuf::from(FILE_A)]
    );
}

#[tokio::test]
async fn a_fill_panic_wakes_waiters_and_a_later_open_retries() {
    let mut source = MockPluginSource::new();
    source
        .expect_fetch()
        .times(1)
        .returning(|_| panic!("test fill panic"));

    source
        .expect_fetch()
        .returning(|_| Ok(plugin_data(PLUGIN_FILES)));

    let state = Arc::new(StorageState::default());
    let cache = ReadThroughCache::new(source, storage(Arc::clone(&state)));
    let plugin = identity();

    let error = bounded(cache.open(&plugin, Path::new(FILE_A)))
        .await
        .expect_err("open should fail");

    assert!(error.to_string().contains("worker stopped"));

    let reader = bounded(cache.open(&plugin, Path::new(FILE_A)))
        .await
        .expect("open should succeed")
        .expect("the file should exist");

    assert_eq!(reader.into_inner().as_slice(), CONTENT_A);
    assert_eq!(state.commits.load(Ordering::SeqCst), 1);
}

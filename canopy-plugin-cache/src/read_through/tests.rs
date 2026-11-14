use std::{future::Future, io::Cursor, time::Duration};

use canopy_plugin_registry::{
    FileStream, MockPluginSource, PluginConfig, PluginData, PluginFilePath, PluginIdentity,
    PluginSourceError,
};
use futures::{StreamExt, stream};
use tokio::io::{AsyncRead, AsyncReadExt};

use crate::{
    PluginCache, PluginCacheError, PluginCacheStorageError, ReadThroughCache,
    storage::{MockPluginStorage, MockWriteTransaction},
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

fn path(value: &str) -> PluginFilePath {
    value.parse().unwrap()
}

fn transaction(files: &[(&str, &[u8])]) -> MockWriteTransaction {
    let mut transaction = MockWriteTransaction::new();
    let mut sequence = mockall::Sequence::new();

    for (name, _) in files {
        let expected = path(name);

        transaction
            .expect_write()
            .withf(move |_, path| *path == expected)
            .times(1)
            .in_sequence(&mut sequence)
            .returning(|_, _| Ok(()));
    }

    transaction
}

fn committed_transaction() -> MockWriteTransaction {
    let mut transaction = transaction(PLUGIN_FILES);

    transaction.expect_commit().times(1).returning(|| Ok(()));

    transaction
}

fn storage(misses: usize, transactions: Vec<MockWriteTransaction>) -> MockPluginStorage {
    let mut storage = MockPluginStorage::new();

    if misses > 0 {
        storage.expect_has().times(misses).returning(|_| Ok(false));
    }

    storage.expect_has().returning(|_| Ok(true));

    storage.expect_open().returning(|plugin, requested| {
        assert_eq!(*plugin, identity());

        Ok(PLUGIN_FILES
            .iter()
            .find(|(name, _)| path(name) == *requested)
            .map(|(_, contents)| {
                Box::new(Cursor::new(contents.to_vec())) as Box<dyn AsyncRead + Send + Unpin>
            }))
    });

    for transaction in transactions {
        storage
            .expect_start_write()
            .withf(|plugin| *plugin == identity())
            .times(1)
            .return_once(move |_| Ok(transaction));
    }

    storage
}

async fn contents(mut reader: Box<dyn AsyncRead + Send + Unpin>) -> Vec<u8> {
    let mut contents = Vec::new();

    reader.read_to_end(&mut contents).await.unwrap();

    contents
}

async fn bounded<F: Future>(future: F) -> F::Output {
    tokio::time::timeout(Duration::from_secs(5), future)
        .await
        .expect("the operation should complete in time")
}

#[tokio::test]
async fn open_returns_cached_files_without_fetching() {
    let cache = ReadThroughCache::new(MockPluginSource::new(), storage(0, vec![]));
    let plugin = identity();

    let reader = bounded(cache.open(&plugin, &path(FILE_A)))
        .await
        .expect("open should succeed")
        .expect("the file should exist");

    assert_eq!(contents(reader).await.as_slice(), CONTENT_A);

    assert!(
        bounded(cache.open(&plugin, &path("missing.html")))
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

    let cache = ReadThroughCache::new(source, storage(2, vec![committed_transaction()]));
    let plugin = identity();

    let reader = bounded(cache.open(&plugin, &path(FILE_A)))
        .await
        .expect("open should succeed")
        .expect("the file should exist");

    assert_eq!(contents(reader).await.as_slice(), CONTENT_A);

    // A later open is served from the cache without refetching.
    let reader = bounded(cache.open(&plugin, &path(FILE_B)))
        .await
        .expect("open should succeed")
        .expect("the file should exist");

    assert_eq!(contents(reader).await.as_slice(), CONTENT_B);
}

#[tokio::test]
async fn concurrent_opens_share_a_single_fill() {
    let mut source = MockPluginSource::new();

    source
        .expect_fetch()
        .times(1)
        .returning(|_| Ok(plugin_data(PLUGIN_FILES)));

    let cache = ReadThroughCache::new(source, storage(3, vec![committed_transaction()]));
    let plugin = identity();

    let first_path = path(FILE_A);
    let second_path = path(FILE_B);

    let (first, second) = bounded(async {
        tokio::join!(
            cache.open(&plugin, &first_path),
            cache.open(&plugin, &second_path)
        )
    })
    .await;

    let first = first
        .expect("open should succeed")
        .expect("the file should exist");

    let second = second
        .expect("open should succeed")
        .expect("the file should exist");

    assert_eq!(contents(first).await.as_slice(), CONTENT_A);
    assert_eq!(contents(second).await.as_slice(), CONTENT_B);
}

#[tokio::test]
async fn dropping_an_open_does_not_cancel_its_fill() {
    let (started, fetch_started) = tokio::sync::oneshot::channel();
    let (release, released) = tokio::sync::oneshot::channel();
    let mut source = MockPluginSource::new();

    source.expect_fetch().times(1).return_once(move |_| {
        let files = stream::once(async move {
            started.send(()).unwrap();
            released.await.unwrap();

            Ok(file_stream(FILE_A, CONTENT_A))
        })
        .boxed();

        Ok(PluginData {
            config: PluginConfig {},
            files,
        })
    });

    let mut transaction = transaction(&[(FILE_A, CONTENT_A)]);

    transaction.expect_commit().times(1).returning(|| Ok(()));

    let cache = ReadThroughCache::new(source, storage(3, vec![transaction]));
    let plugin = identity();
    let requested = path(FILE_A);
    let mut open = Box::pin(cache.open(&plugin, &requested));

    // Keep the fill blocked while cancelling its original caller.
    bounded(async {
        tokio::select! {
            _ = &mut open => panic!("open completed before release"),
            result = fetch_started => result.unwrap(),
        }
    })
    .await;

    drop(open);

    // Poll the new caller before releasing the existing fill.
    let reader = bounded(async {
        tokio::join!(cache.open(&plugin, &requested), async {
            release.send(()).unwrap();
        })
        .0
    })
    .await
    .expect("open should succeed")
    .expect("the file should exist");

    assert_eq!(contents(reader).await.as_slice(), CONTENT_A);
}

#[tokio::test]
async fn the_fill_rechecks_storage_before_fetching() {
    let mut storage = MockPluginStorage::new();

    storage.expect_has().times(1).returning(|_| Ok(false));

    storage.expect_has().times(1).returning(|_| Ok(true));

    storage
        .expect_open()
        .returning(|_, _| Ok(Some(Box::new(Cursor::new(CONTENT_A.to_vec())))));

    let cache = ReadThroughCache::new(MockPluginSource::new(), storage);

    let reader = bounded(cache.open(&identity(), &path(FILE_A)))
        .await
        .expect("open should succeed")
        .expect("the file should exist");

    assert_eq!(contents(reader).await.as_slice(), CONTENT_A);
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

    let cache = ReadThroughCache::new(source, storage(5, vec![committed_transaction()]));
    let plugin = identity();

    let first_path = path(FILE_A);
    let second_path = path(FILE_B);

    let (first, second) = bounded(async {
        tokio::join!(
            cache.open(&plugin, &first_path),
            cache.open(&plugin, &second_path)
        )
    })
    .await;

    assert!(matches!(first, Err(PluginCacheError::PluginUnavailable)));
    assert!(matches!(second, Err(PluginCacheError::PluginUnavailable)));

    let reader = bounded(cache.open(&plugin, &path(FILE_A)))
        .await
        .expect("open should succeed")
        .expect("the file should exist");

    assert_eq!(contents(reader).await.as_slice(), CONTENT_A);
}

#[tokio::test]
async fn a_write_failure_fails_the_fill_and_a_later_open_retries() {
    let mut source = MockPluginSource::new();

    source
        .expect_fetch()
        .returning(|_| Ok(plugin_data(PLUGIN_FILES)));

    let mut failed = MockWriteTransaction::new();

    failed.expect_write().times(1).returning(|_, _| {
        Err(PluginCacheStorageError::EngineError(anyhow::anyhow!(
            "test write failure"
        )))
    });

    let cache = ReadThroughCache::new(source, storage(4, vec![failed, committed_transaction()]));
    let plugin = identity();

    let error = bounded(cache.open(&plugin, &path(FILE_A)))
        .await
        .err()
        .expect("open should fail");

    assert!(error.to_string().contains("test write failure"));

    let reader = bounded(cache.open(&plugin, &path(FILE_A)))
        .await
        .expect("open should succeed")
        .expect("the file should exist");

    assert_eq!(contents(reader).await.as_slice(), CONTENT_A);
}

#[tokio::test]
async fn a_commit_failure_fails_the_fill_and_a_later_open_retries() {
    let mut source = MockPluginSource::new();

    source
        .expect_fetch()
        .returning(|_| Ok(plugin_data(PLUGIN_FILES)));

    let mut failed = transaction(PLUGIN_FILES);

    failed.expect_commit().times(1).returning(|| {
        Err(PluginCacheStorageError::EngineError(anyhow::anyhow!(
            "test commit failure"
        )))
    });

    let cache = ReadThroughCache::new(source, storage(4, vec![failed, committed_transaction()]));
    let plugin = identity();

    let error = bounded(cache.open(&plugin, &path(FILE_A)))
        .await
        .err()
        .expect("open should fail");

    assert!(error.to_string().contains("test commit failure"));

    let reader = bounded(cache.open(&plugin, &path(FILE_A)))
        .await
        .expect("open should succeed")
        .expect("the file should exist");

    assert_eq!(contents(reader).await.as_slice(), CONTENT_A);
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

    let cache = ReadThroughCache::new(
        source,
        storage(2, vec![transaction(&[(FILE_A, CONTENT_A)])]),
    );

    let error = bounded(cache.open(&identity(), &path(FILE_A)))
        .await
        .err()
        .expect("open should fail");

    assert!(error.to_string().contains("invalid package contents"));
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

    let cache = ReadThroughCache::new(source, storage(4, vec![committed_transaction()]));
    let plugin = identity();

    let error = bounded(cache.open(&plugin, &path(FILE_A)))
        .await
        .err()
        .expect("open should fail");

    assert!(error.to_string().contains("worker stopped"));

    let reader = bounded(cache.open(&plugin, &path(FILE_A)))
        .await
        .expect("open should succeed")
        .expect("the file should exist");

    assert_eq!(contents(reader).await.as_slice(), CONTENT_A);
}

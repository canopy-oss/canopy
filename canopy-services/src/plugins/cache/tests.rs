use std::{
    io::Cursor,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use bytes::Bytes;
use canopy_protocol::{PluginDigest, PluginFilePath};
use flate2::{Compression, GzBuilder};
use futures::stream;
use tokio::{io::AsyncReadExt, sync::Notify};

use crate::{
    object_storage::{MockObjectStorage, ObjectKey, ObjectStream},
    plugins::{
        PluginDataCache, PluginDataCacheError, ReadThroughPluginDataCache,
        archive::sha256_digest,
        plugin_archive_key,
        storage::{DEFAULT_MAX_CACHE_BYTES, DiskBackedPluginStorage, MockPluginCacheStorage},
    },
};

fn build_npm_bundle(entries: &[(&str, &[u8])]) -> (Vec<u8>, PluginDigest) {
    let gz = GzBuilder::new()
        .mtime(0)
        .write(Vec::new(), Compression::default());

    let mut builder = tar::Builder::new(gz);

    let mut all_entries: Vec<(String, &[u8])> = vec![
        (
            "package/package.json".to_owned(),
            br#"{"name":"@canopy/test","version":"1.0.0"}"#.as_slice(),
        ),
        ("package/README.md".to_owned(), b"# Readme".as_slice()),
    ];

    for (path, bytes) in entries {
        all_entries.push((format!("package/dist/files/{path}"), *bytes));
    }

    for (path, bytes) in all_entries {
        let mut header = tar::Header::new_gnu();
        header.set_size(bytes.len() as u64);
        header.set_mode(0o644);
        header.set_mtime(0);
        header.set_cksum();

        builder
            .append_data(&mut header, path, Cursor::new(bytes))
            .unwrap();
    }

    let archive = builder.into_inner().unwrap().finish().unwrap();
    let digest = sha256_digest(&archive);

    (archive, digest)
}

fn prefix() -> ObjectKey {
    "plugins".parse().unwrap()
}

#[tokio::test]
async fn caches_unpacked_dist_files_on_disk_excludes_package_metadata_and_reuses_cache() {
    let dir = tempfile::tempdir().unwrap();

    let (archive, digest) = build_npm_bundle(&[
        ("frontend.js", b"export default 1;"),
        ("assets/logo.svg", b"<svg/>"),
    ]);

    let expected_key = plugin_archive_key(&prefix(), &digest);
    let fetches = Arc::new(AtomicUsize::new(0));
    let fetch_counter = Arc::clone(&fetches);
    let archive_bytes = archive.clone();
    let mut object_storage = MockObjectStorage::new();

    object_storage
        .expect_get()
        .withf(move |key| key == &expected_key)
        .times(1)
        .returning(move |_| {
            fetch_counter.fetch_add(1, Ordering::SeqCst);

            Ok(Some(ObjectStream::from_bytes(
                "application/gzip",
                archive_bytes.clone(),
            )))
        });

    let cache = ReadThroughPluginDataCache::new(
        Arc::new(object_storage),
        prefix(),
        DiskBackedPluginStorage::new(dir.path().to_path_buf(), DEFAULT_MAX_CACHE_BYTES),
    );

    let mut frontend = cache
        .open(&digest, &PluginFilePath::frontend_script())
        .await
        .unwrap()
        .unwrap();

    let mut text = String::new();
    frontend.read_to_string(&mut text).await.unwrap();

    assert_eq!(text, "export default 1;");

    let mut logo = cache
        .open(&digest, &PluginFilePath::new("assets/logo.svg").unwrap())
        .await
        .unwrap()
        .unwrap();

    let mut svg = String::new();
    logo.read_to_string(&mut svg).await.unwrap();

    assert_eq!(svg, "<svg/>");

    // Non-dist npm package files must never be extracted into the cache.
    for excluded in ["package.json", "README.md", "missing.txt"] {
        let missing = cache
            .open(&digest, &PluginFilePath::new(excluded).unwrap())
            .await
            .unwrap();

        assert!(missing.is_none(), "expected {excluded} to be absent");
    }

    assert_eq!(fetches.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn streams_multi_chunk_archive_and_large_files_into_disk_cache() {
    let dir = tempfile::tempdir().unwrap();
    let large_asset: Vec<u8> = (0..200_000).map(|i| (i % 251) as u8).collect();

    let (archive, digest) = build_npm_bundle(&[
        ("frontend.js", b"export default 1;"),
        ("assets/large.bin", &large_asset),
    ]);

    let chunks: Vec<Bytes> = archive.chunks(257).map(Bytes::copy_from_slice).collect();
    let mut object_storage = MockObjectStorage::new();

    object_storage.expect_get().times(1).returning(move |_| {
        let body = Box::pin(stream::iter(chunks.clone().into_iter().map(Ok)));

        Ok(Some(ObjectStream::new("application/gzip", None, body)))
    });

    let cache = ReadThroughPluginDataCache::new(
        Arc::new(object_storage),
        prefix(),
        DiskBackedPluginStorage::new(dir.path().to_path_buf(), DEFAULT_MAX_CACHE_BYTES),
    );

    let mut reader = cache
        .open(&digest, &PluginFilePath::new("assets/large.bin").unwrap())
        .await
        .unwrap()
        .unwrap();

    let mut out = Vec::new();
    reader.read_to_end(&mut out).await.unwrap();

    assert_eq!(out, large_asset);
}

#[tokio::test]
async fn deduplicates_concurrent_fills_for_same_digest() {
    let dir = tempfile::tempdir().unwrap();
    let (archive, digest) = build_npm_bundle(&[("frontend.js", b"concurrent")]);
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let started_clone = Arc::clone(&started);
    let release_clone = Arc::clone(&release);
    let mut object_storage = MockObjectStorage::new();

    object_storage.expect_get().times(1).returning(move |_| {
        let bytes = Bytes::from(archive.clone());
        let started = Arc::clone(&started_clone);
        let release = Arc::clone(&release_clone);

        let body = Box::pin(stream::once(async move {
            started.notify_one();
            release.notified().await;

            Ok(bytes)
        }));

        Ok(Some(ObjectStream {
            content_type: "application/gzip".to_owned(),
            content_length: None,
            body,
        }))
    });

    let cache = Arc::new(ReadThroughPluginDataCache::new(
        Arc::new(object_storage),
        prefix(),
        DiskBackedPluginStorage::new(dir.path().to_path_buf(), DEFAULT_MAX_CACHE_BYTES),
    ));

    let c1 = Arc::clone(&cache);
    let d1 = digest.clone();

    let t1 = tokio::spawn(async move {
        let mut r = c1
            .open(&d1, &PluginFilePath::frontend_script())
            .await
            .unwrap()
            .unwrap();

        let mut out = String::new();
        r.read_to_string(&mut out).await.unwrap();

        out
    });

    started.notified().await;

    let c2 = Arc::clone(&cache);
    let d2 = digest.clone();

    let t2 = tokio::spawn(async move {
        let mut r = c2
            .open(&d2, &PluginFilePath::frontend_script())
            .await
            .unwrap()
            .unwrap();

        let mut out = String::new();
        r.read_to_string(&mut out).await.unwrap();

        out
    });

    tokio::task::yield_now().await;
    release.notify_one();

    assert_eq!(t1.await.unwrap(), "concurrent");
    assert_eq!(t2.await.unwrap(), "concurrent");
}

#[tokio::test]
async fn maps_missing_archive_to_plugin_unavailable() {
    let mut object_storage = MockObjectStorage::new();
    object_storage.expect_get().times(1).returning(|_| Ok(None));

    let mut storage = MockPluginCacheStorage::new();
    storage.expect_has().returning(|_| Ok(false));

    let cache = ReadThroughPluginDataCache::new(Arc::new(object_storage), prefix(), storage);
    let digest = PluginDigest::new("a".repeat(64)).unwrap();

    let err = cache
        .open(&digest, &PluginFilePath::frontend_script())
        .await
        .err()
        .unwrap();

    assert!(matches!(err, PluginDataCacheError::PluginUnavailable));
}

#[tokio::test]
async fn rejects_corrupted_archive_digest_mismatch_before_starting_cache_write() {
    let (archive, _actual_digest) = build_npm_bundle(&[("frontend.js", b"tampered")]);
    let wrong_digest = PluginDigest::new("b".repeat(64)).unwrap();
    let mut object_storage = MockObjectStorage::new();

    object_storage.expect_get().times(1).returning(move |_| {
        Ok(Some(ObjectStream::from_bytes(
            "application/gzip",
            archive.clone(),
        )))
    });

    let mut storage = MockPluginCacheStorage::new();
    storage.expect_has().returning(|_| Ok(false));
    storage.expect_start_write().times(0);

    let cache = ReadThroughPluginDataCache::new(Arc::new(object_storage), prefix(), storage);

    let err = cache
        .open(&wrong_digest, &PluginFilePath::frontend_script())
        .await
        .err()
        .unwrap();

    assert!(matches!(err, PluginDataCacheError::ProviderError(_)));
}

#[tokio::test]
async fn aborts_cache_write_without_committing_when_archive_contains_symlink() {
    let dir = tempfile::tempdir().unwrap();

    let gz = GzBuilder::new()
        .mtime(0)
        .write(Vec::new(), Compression::default());

    let mut builder = tar::Builder::new(gz);

    let mut header = tar::Header::new_gnu();
    header.set_size(2);
    header.set_mode(0o644);
    header.set_mtime(0);
    header.set_cksum();

    builder
        .append_data(
            &mut header,
            "package/dist/files/frontend.js",
            Cursor::new(b"ok"),
        )
        .unwrap();

    let mut link = tar::Header::new_gnu();
    link.set_entry_type(tar::EntryType::Symlink);
    link.set_size(0);
    link.set_cksum();

    builder
        .append_link(&mut link, "package/dist/files/evil.js", "/etc/passwd")
        .unwrap();

    let archive = builder.into_inner().unwrap().finish().unwrap();
    let digest = sha256_digest(&archive);
    let mut object_storage = MockObjectStorage::new();

    object_storage.expect_get().times(1).returning(move |_| {
        Ok(Some(ObjectStream::from_bytes(
            "application/gzip",
            archive.clone(),
        )))
    });

    let disk_storage =
        DiskBackedPluginStorage::new(dir.path().to_path_buf(), DEFAULT_MAX_CACHE_BYTES);
    let cache = ReadThroughPluginDataCache::new(Arc::new(object_storage), prefix(), disk_storage);

    let err = cache
        .open(&digest, &PluginFilePath::frontend_script())
        .await
        .err()
        .unwrap();

    assert!(matches!(err, PluginDataCacheError::ProviderError(_)));
    assert!(!dir.path().join("data").join(digest.as_str()).exists());
}

#[tokio::test]
async fn refills_from_object_storage_after_bounded_disk_cache_eviction() {
    let dir = tempfile::tempdir().unwrap();
    let (archive_a, digest_a) = build_npm_bundle(&[("frontend.js", &[b'a'; 128])]);
    let (archive_b, digest_b) = build_npm_bundle(&[("frontend.js", &[b'b'; 128])]);
    let key_a = plugin_archive_key(&prefix(), &digest_a);
    let fetches_a = Arc::new(AtomicUsize::new(0));
    let fetches_a_clone = Arc::clone(&fetches_a);
    let bytes_a = archive_a.clone();
    let bytes_b = archive_b.clone();
    let mut object_storage = MockObjectStorage::new();

    object_storage.expect_get().times(3).returning(move |key| {
        if key == &key_a {
            fetches_a_clone.fetch_add(1, Ordering::SeqCst);

            Ok(Some(ObjectStream::from_bytes(
                "application/gzip",
                bytes_a.clone(),
            )))
        } else {
            Ok(Some(ObjectStream::from_bytes(
                "application/gzip",
                bytes_b.clone(),
            )))
        }
    });

    let cache = ReadThroughPluginDataCache::new(
        Arc::new(object_storage),
        prefix(),
        DiskBackedPluginStorage::new(dir.path().to_path_buf(), 150),
    );

    let mut first = cache
        .open(&digest_a, &PluginFilePath::frontend_script())
        .await
        .unwrap()
        .unwrap();

    let mut buf = Vec::new();
    first.read_to_end(&mut buf).await.unwrap();

    assert_eq!(buf, vec![b'a'; 128]);

    let mut second = cache
        .open(&digest_b, &PluginFilePath::frontend_script())
        .await
        .unwrap()
        .unwrap();

    buf.clear();
    second.read_to_end(&mut buf).await.unwrap();

    assert_eq!(buf, vec![b'b'; 128]);

    let mut refetched = cache
        .open(&digest_a, &PluginFilePath::frontend_script())
        .await
        .unwrap()
        .unwrap();

    buf.clear();
    refetched.read_to_end(&mut buf).await.unwrap();

    assert_eq!(buf, vec![b'a'; 128]);
    assert_eq!(fetches_a.load(Ordering::SeqCst), 2);
}

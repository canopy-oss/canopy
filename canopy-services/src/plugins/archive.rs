//! Streaming staging, SHA-256 verification, and bounded unpacking for raw npm plugin `.tgz` archives.

use std::{
    collections::HashSet,
    io::{self, Read},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use bytes::Bytes;
use canopy_protocol::{PluginDigest, PluginFilePath};
use flate2::read::GzDecoder;
use sha2::{Digest, Sha256};
use tempfile::NamedTempFile;
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    sync::mpsc,
    task::JoinHandle,
};
use tokio_util::io::StreamReader;

use crate::object_storage::ObjectStream;

/// Maximum compressed archive size accepted when reading a plugin package.
pub const MAX_COMPRESSED_ARCHIVE_BYTES: u64 = 64 * 1024 * 1024;
/// Maximum total uncompressed size across all entries scanned in a plugin archive.
pub const MAX_UNCOMPRESSED_BUNDLE_BYTES: u64 = 128 * 1024 * 1024;
/// Maximum number of runtime files permitted under `package/dist/files/`.
pub const MAX_BUNDLE_FILES: usize = 4096;
/// Maximum total tar entries (including directories and skipped entries) scanned in an archive.
pub const MAX_ARCHIVE_ENTRIES: usize = 10_000;
/// Tar path prefix for built runtime files inside an `npm pack` archive.
pub const DIST_FILES_PREFIX: &str = "package/dist/files/";

const STREAM_CHUNK_BYTES: usize = 64 * 1024;
const ENTRY_CHUNK_QUEUE_DEPTH: usize = 4;

/// Errors returned while staging, verifying, or unpacking a plugin archive.
#[derive(Debug, thiserror::Error)]
pub enum PluginArchiveError {
    #[error("plugin archive exceeds size limit of {max_bytes} bytes")]
    TooLarge { max_bytes: u64 },
    #[error("failed to read plugin archive stream: {0}")]
    Read(#[source] anyhow::Error),
    #[error("invalid plugin archive: {0}")]
    Invalid(#[source] anyhow::Error),
    #[error("archive storage error: {0}")]
    Io(#[source] anyhow::Error),
}

/// Reader wrapper that aborts with an error when more than `max_bytes` are read.
pub struct BoundedReader<R> {
    inner: R,
    remaining: u64,
    exceeded: Arc<AtomicBool>,
}

impl<R> BoundedReader<R> {
    /// Creates a bounded reader limited to `max_bytes`, setting `exceeded` if the limit is crossed.
    pub fn new(inner: R, max_bytes: u64, exceeded: Arc<AtomicBool>) -> Self {
        Self {
            inner,
            remaining: max_bytes,
            exceeded,
        }
    }
}

impl<R: Read> Read for BoundedReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }

        if self.remaining == 0 {
            let mut probe = [0u8; 1];

            if self.inner.read(&mut probe)? > 0 {
                self.exceeded.store(true, Ordering::SeqCst);

                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "decompressed archive exceeds size limit",
                ));
            }

            return Ok(0);
        }

        let allowed = usize::try_from(self.remaining).unwrap_or(usize::MAX);
        let cap = buf.len().min(allowed);
        let read = self.inner.read(&mut buf[..cap])?;
        self.remaining = self.remaining.saturating_sub(read as u64);

        Ok(read)
    }
}

/// Computes the lowercase hexadecimal SHA-256 [`PluginDigest`] of `bytes`.
pub fn sha256_digest(bytes: &[u8]) -> PluginDigest {
    let hash = Sha256::digest(bytes);

    PluginDigest::new_unchecked(hex::encode(hash))
}

enum ArchiveBacking {
    Temp(NamedTempFile),
    Path(PathBuf),
}

/// Raw `.tgz` plugin archive staged on disk with its verified size and SHA-256 digest.
pub struct StagedArchive {
    backing: ArchiveBacking,
    size_bytes: u64,
    digest: PluginDigest,
}

impl StagedArchive {
    /// Streams `reader` into a temporary file on disk, enforcing `max_bytes` and computing SHA-256.
    pub async fn from_reader<R>(mut reader: R, max_bytes: u64) -> Result<Self, PluginArchiveError>
    where
        R: AsyncRead + Send + Unpin,
    {
        let span = tracing::Span::current();

        let (temp, std_file) = tokio::task::spawn_blocking(move || -> io::Result<_> {
            span.in_scope(|| {
                let temp = NamedTempFile::new()?;
                let file = temp.reopen()?;

                Ok((temp, file))
            })
        })
        .await
        .map_err(|error| PluginArchiveError::Io(error.into()))?
        .map_err(|error| PluginArchiveError::Io(error.into()))?;

        let mut writer = tokio::fs::File::from_std(std_file);
        let mut hasher = Sha256::new();
        let mut buf = vec![0u8; STREAM_CHUNK_BYTES];
        let mut size_bytes: u64 = 0;

        loop {
            let read = reader
                .read(&mut buf)
                .await
                .map_err(|error| PluginArchiveError::Read(error.into()))?;

            if read == 0 {
                break;
            }

            size_bytes = size_bytes.saturating_add(read as u64);

            if size_bytes > max_bytes {
                return Err(PluginArchiveError::TooLarge { max_bytes });
            }

            hasher.update(&buf[..read]);

            writer
                .write_all(&buf[..read])
                .await
                .map_err(|error| PluginArchiveError::Io(error.into()))?;
        }

        writer
            .flush()
            .await
            .map_err(|error| PluginArchiveError::Io(error.into()))?;

        let digest = PluginDigest::new_unchecked(hex::encode(hasher.finalize()));

        Ok(Self {
            backing: ArchiveBacking::Temp(temp),
            size_bytes,
            digest,
        })
    }

    /// Indexes an existing `.tgz` archive on disk, enforcing `max_bytes` and computing SHA-256.
    pub async fn from_path(path: PathBuf, max_bytes: u64) -> Result<Self, PluginArchiveError> {
        let mut reader = tokio::fs::File::open(&path)
            .await
            .map_err(|error| PluginArchiveError::Io(error.into()))?;

        let mut hasher = Sha256::new();
        let mut buf = vec![0u8; STREAM_CHUNK_BYTES];
        let mut size_bytes: u64 = 0;

        loop {
            let read = reader
                .read(&mut buf)
                .await
                .map_err(|error| PluginArchiveError::Io(error.into()))?;

            if read == 0 {
                break;
            }

            size_bytes = size_bytes.saturating_add(read as u64);

            if size_bytes > max_bytes {
                return Err(PluginArchiveError::TooLarge { max_bytes });
            }

            hasher.update(&buf[..read]);
        }

        let digest = PluginDigest::new_unchecked(hex::encode(hasher.finalize()));

        Ok(Self {
            backing: ArchiveBacking::Path(path),
            size_bytes,
            digest,
        })
    }

    pub fn digest(&self) -> &PluginDigest {
        &self.digest
    }

    pub fn size_bytes(&self) -> u64 {
        self.size_bytes
    }

    /// Verifies that the staged archive digest matches `expected`.
    pub fn verify_digest(&self, expected: &PluginDigest) -> Result<(), PluginArchiveError> {
        if self.digest != *expected {
            return Err(PluginArchiveError::Invalid(anyhow::anyhow!(
                "plugin archive digest mismatch: expected {expected}, got {}",
                self.digest
            )));
        }

        Ok(())
    }

    /// Opens an independent synchronous file handle positioned at the start of the staged archive.
    pub fn open_std(&self) -> Result<std::fs::File, PluginArchiveError> {
        match &self.backing {
            ArchiveBacking::Temp(temp) => temp.reopen(),
            ArchiveBacking::Path(path) => std::fs::File::open(path),
        }
        .map_err(|error| PluginArchiveError::Io(error.into()))
    }

    /// Opens an [`ObjectStream`] that streams the raw archive bytes from disk.
    pub fn to_object_stream(
        &self,
        content_type: impl Into<String>,
    ) -> Result<ObjectStream, PluginArchiveError> {
        let file = tokio::fs::File::from_std(self.open_std()?);

        Ok(ObjectStream::from_reader(
            content_type,
            Some(self.size_bytes),
            file,
        ))
    }
}

/// One validated runtime file entry streamed out of an npm `.tgz` archive.
pub struct UnpackedEntry {
    pub path: PluginFilePath,
    pub reader: Box<dyn AsyncRead + Send + Unpin>,
}

/// Streams validated `package/dist/files/*` entries from a raw npm `.tgz` file without
/// buffering the entire archive or individual files in memory.
pub fn spawn_dist_file_unpacker(
    file: std::fs::File,
) -> (
    mpsc::Receiver<UnpackedEntry>,
    JoinHandle<Result<(), PluginArchiveError>>,
) {
    let (entry_tx, entry_rx) = mpsc::channel(1);

    let span = tracing::Span::current();

    let handle = tokio::task::spawn_blocking(move || {
        span.in_scope(|| unpack_dist_files_blocking(file, entry_tx))
    });

    (entry_rx, handle)
}

fn unpack_dist_files_blocking(
    file: std::fs::File,
    entry_tx: mpsc::Sender<UnpackedEntry>,
) -> Result<(), PluginArchiveError> {
    let exceeded = Arc::new(AtomicBool::new(false));
    let decoder = GzDecoder::new(file);

    let bounded = BoundedReader::new(
        decoder,
        MAX_UNCOMPRESSED_BUNDLE_BYTES,
        Arc::clone(&exceeded),
    );

    let mut tar = tar::Archive::new(bounded);
    let mut seen_entries: usize = 0;
    let mut seen_files: HashSet<PluginFilePath> = HashSet::new();

    let map_io_err = |error: io::Error| {
        if exceeded.load(Ordering::SeqCst) {
            PluginArchiveError::TooLarge {
                max_bytes: MAX_UNCOMPRESSED_BUNDLE_BYTES,
            }
        } else {
            PluginArchiveError::Invalid(error.into())
        }
    };

    let entries = tar.entries().map_err(map_io_err)?;

    for entry in entries {
        seen_entries += 1;

        if seen_entries > MAX_ARCHIVE_ENTRIES {
            return Err(PluginArchiveError::Invalid(anyhow::anyhow!(
                "plugin archive exceeds maximum entry count of {MAX_ARCHIVE_ENTRIES}"
            )));
        }

        let mut entry = entry.map_err(map_io_err)?;
        let entry_type = entry.header().entry_type();

        if entry_type.is_dir() {
            continue;
        }

        if !entry_type.is_file() {
            return Err(PluginArchiveError::Invalid(anyhow::anyhow!(
                "archive may only contain regular files"
            )));
        }

        let normalized = {
            let raw_path = entry
                .path()
                .map_err(|error| PluginArchiveError::Invalid(error.into()))?;

            let path_str = raw_path.to_str().ok_or_else(|| {
                PluginArchiveError::Invalid(anyhow::anyhow!("non-UTF-8 file path"))
            })?;

            path_str.strip_prefix("./").unwrap_or(path_str).to_owned()
        };

        let Some(rel) = normalized.strip_prefix(DIST_FILES_PREFIX) else {
            continue;
        };

        if seen_files.len() >= MAX_BUNDLE_FILES {
            return Err(PluginArchiveError::Invalid(anyhow::anyhow!(
                "plugin archive exceeds maximum file count of {MAX_BUNDLE_FILES}"
            )));
        }

        let file_path =
            PluginFilePath::new(rel).map_err(|error| PluginArchiveError::Invalid(error.into()))?;

        if !seen_files.insert(file_path.clone()) {
            return Err(PluginArchiveError::Invalid(anyhow::anyhow!(
                "duplicate archive entry: {}",
                file_path.as_path().display()
            )));
        }

        let (chunk_tx, chunk_rx) = mpsc::channel::<io::Result<Bytes>>(ENTRY_CHUNK_QUEUE_DEPTH);

        let chunk_stream = futures::stream::unfold(chunk_rx, |mut rx| async move {
            rx.recv().await.map(|item| (item, rx))
        });

        let unpacked = UnpackedEntry {
            path: file_path,
            reader: Box::new(StreamReader::new(Box::pin(chunk_stream))),
        };

        if entry_tx.blocking_send(unpacked).is_err() {
            return Ok(());
        }

        let mut buf = vec![0u8; STREAM_CHUNK_BYTES];

        loop {
            match entry.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if chunk_tx
                        .blocking_send(Ok(Bytes::copy_from_slice(&buf[..n])))
                        .is_err()
                    {
                        return Ok(());
                    }
                }
                Err(error) => {
                    let archive_err = map_io_err(error);
                    let _ = chunk_tx.blocking_send(Err(io::Error::other(archive_err.to_string())));

                    return Err(archive_err);
                }
            }
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use std::{collections::BTreeMap, io::Cursor};

    use flate2::{Compression, GzBuilder};

    use super::*;

    fn build_tgz(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let gz = GzBuilder::new()
            .mtime(0)
            .write(Vec::new(), Compression::default());

        let mut builder = tar::Builder::new(gz);

        for (path, bytes) in entries {
            let mut header = tar::Header::new_gnu();
            header.set_size(bytes.len() as u64);
            header.set_mode(0o644);
            header.set_mtime(0);
            header.set_cksum();

            builder
                .append_data(&mut header, *path, Cursor::new(bytes))
                .unwrap();
        }

        builder.into_inner().unwrap().finish().unwrap()
    }

    #[tokio::test]
    async fn staged_archive_streams_hashes_and_verifies_digest() {
        let raw = build_tgz(&[
            (
                "package/package.json",
                br#"{"name":"demo","version":"1.0.0"}"#,
            ),
            ("package/README.md", b"# ignored"),
            ("package/dist/files/frontend.js", b"console.log('hi')"),
            ("package/dist/files/assets/logo.svg", b"<svg/>"),
        ]);

        let expected = sha256_digest(&raw);
        let staged = StagedArchive::from_reader(Cursor::new(raw.clone()), 1024 * 1024)
            .await
            .unwrap();

        assert_eq!(staged.size_bytes(), raw.len() as u64);
        assert_eq!(staged.digest(), &expected);
        assert!(staged.verify_digest(&expected).is_ok());

        let wrong = PluginDigest::new("0".repeat(64)).unwrap();

        assert!(matches!(
            staged.verify_digest(&wrong),
            Err(PluginArchiveError::Invalid(_))
        ));

        let streamed = staged
            .to_object_stream("application/gzip")
            .unwrap()
            .collect_bytes()
            .await
            .unwrap();

        assert_eq!(streamed.as_ref(), raw.as_slice());
    }

    #[tokio::test]
    async fn staged_archive_enforces_max_bytes_for_readers_and_paths() {
        let data = vec![b'x'; 32];

        assert!(matches!(
            StagedArchive::from_reader(Cursor::new(data.clone()), 16).await,
            Err(PluginArchiveError::TooLarge { max_bytes: 16 })
        ));

        let dir = tempfile::tempdir().unwrap();
        let file_path = dir.path().join("plugin.tgz");
        std::fs::write(&file_path, &data).unwrap();

        assert!(matches!(
            StagedArchive::from_path(file_path.clone(), 16).await,
            Err(PluginArchiveError::TooLarge { max_bytes: 16 })
        ));

        let staged = StagedArchive::from_path(file_path, 32).await.unwrap();

        assert_eq!(staged.size_bytes(), 32);
        assert_eq!(staged.digest(), &sha256_digest(&data));
    }

    #[tokio::test]
    async fn spawn_dist_file_unpacker_extracts_only_dist_files_with_stripped_prefix() {
        let raw = build_tgz(&[
            (
                "package/package.json",
                br#"{"name":"demo","version":"1.0.0"}"#,
            ),
            ("package/README.md", b"# ignored"),
            ("package/dist/files/frontend.js", b"export const ui = 1;"),
            ("package/dist/files/server.js", b"export default {};"),
            ("package/dist/files/assets/logo.svg", b"<svg/>"),
        ]);

        let staged = StagedArchive::from_reader(Cursor::new(raw), MAX_COMPRESSED_ARCHIVE_BYTES)
            .await
            .unwrap();

        let (mut entries, handle) = spawn_dist_file_unpacker(staged.open_std().unwrap());
        let mut unpacked = BTreeMap::new();

        while let Some(mut entry) = entries.recv().await {
            let mut buf = Vec::new();
            entry.reader.read_to_end(&mut buf).await.unwrap();
            unpacked.insert(entry.path, buf);
        }

        handle.await.unwrap().unwrap();

        assert_eq!(unpacked.len(), 3);
        assert_eq!(
            unpacked[&PluginFilePath::frontend_script()],
            b"export const ui = 1;"
        );
        assert_eq!(
            unpacked[&PluginFilePath::server_module()],
            b"export default {};"
        );
        assert_eq!(
            unpacked[&PluginFilePath::new("assets/logo.svg").unwrap()],
            b"<svg/>"
        );
    }

    #[tokio::test]
    async fn spawn_dist_file_unpacker_rejects_symlinks_and_duplicate_entries() {
        let gz = GzBuilder::new()
            .mtime(0)
            .write(Vec::new(), Compression::default());

        let mut builder = tar::Builder::new(gz);
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(tar::EntryType::Symlink);
        header.set_size(0);
        header.set_cksum();

        builder
            .append_link(&mut header, "package/dist/files/evil.js", "/etc/passwd")
            .unwrap();

        let symlink_archive = builder.into_inner().unwrap().finish().unwrap();

        let staged =
            StagedArchive::from_reader(Cursor::new(symlink_archive), MAX_COMPRESSED_ARCHIVE_BYTES)
                .await
                .unwrap();

        let (mut entries, handle) = spawn_dist_file_unpacker(staged.open_std().unwrap());

        assert!(entries.recv().await.is_none());
        assert!(matches!(
            handle.await.unwrap(),
            Err(PluginArchiveError::Invalid(_))
        ));

        let dup_archive = build_tgz(&[
            ("package/dist/files/frontend.js", b"one"),
            ("package/dist/files/frontend.js", b"two"),
        ]);

        let staged_dup =
            StagedArchive::from_reader(Cursor::new(dup_archive), MAX_COMPRESSED_ARCHIVE_BYTES)
                .await
                .unwrap();

        let (mut dup_entries, dup_handle) =
            spawn_dist_file_unpacker(staged_dup.open_std().unwrap());

        while let Some(mut entry) = dup_entries.recv().await {
            let mut buf = Vec::new();
            let _ = entry.reader.read_to_end(&mut buf).await;
        }

        assert!(matches!(
            dup_handle.await.unwrap(),
            Err(PluginArchiveError::Invalid(_))
        ));
    }

    #[test]
    fn bounded_reader_marks_exceeded_when_limit_is_crossed() {
        let exceeded = Arc::new(AtomicBool::new(false));
        let mut reader = BoundedReader::new(Cursor::new(vec![b'a'; 16]), 8, Arc::clone(&exceeded));
        let mut out = Vec::new();

        let err = reader.read_to_end(&mut out).unwrap_err();

        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        assert!(exceeded.load(Ordering::SeqCst));
    }
}

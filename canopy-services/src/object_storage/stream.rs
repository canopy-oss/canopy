use std::fmt;

use bytes::{Bytes, BytesMut};
use futures::{StreamExt, TryStreamExt, stream::BoxStream};
use tokio::io::AsyncRead;
use tokio_util::io::ReaderStream;

use super::ObjectStorageError;

/// Boxed byte-chunk stream used for streaming reads and writes in [`super::ObjectStorage`].
pub type ObjectByteStream = BoxStream<'static, Result<Bytes, ObjectStorageError>>;

/// Streaming object payload and metadata for [`super::ObjectStorage`].
pub struct ObjectStream {
    pub content_type: String,
    pub content_length: Option<u64>,
    pub body: ObjectByteStream,
}

impl ObjectStream {
    pub fn new(
        content_type: impl Into<String>,
        content_length: Option<u64>,
        body: ObjectByteStream,
    ) -> Self {
        Self {
            content_type: content_type.into(),
            content_length,
            body,
        }
    }

    pub fn from_bytes(content_type: impl Into<String>, bytes: impl Into<Bytes>) -> Self {
        let bytes = bytes.into();
        let len = bytes.len() as u64;
        let body = if bytes.is_empty() {
            futures::stream::empty().boxed()
        } else {
            futures::stream::once(std::future::ready(Ok(bytes))).boxed()
        };

        Self {
            content_type: content_type.into(),
            content_length: Some(len),
            body,
        }
    }

    /// Wraps an asynchronous reader as a streaming [`ObjectStream`].
    pub fn from_reader<R>(
        content_type: impl Into<String>,
        content_length: Option<u64>,
        reader: R,
    ) -> Self
    where
        R: AsyncRead + Send + Unpin + 'static,
    {
        let body = ReaderStream::new(reader)
            .map_err(|error| ObjectStorageError::Storage(error.into()))
            .boxed();

        Self {
            content_type: content_type.into(),
            content_length,
            body,
        }
    }

    /// Enforces a maximum byte length while streaming, failing with [`ObjectStorageError::TooLarge`].
    pub fn with_max_bytes(self, max_bytes: u64) -> Self {
        if self.content_length.is_some_and(|len| len > max_bytes) {
            let body =
                futures::stream::once(std::future::ready(Err(ObjectStorageError::TooLarge {
                    max_bytes,
                })))
                .boxed();

            return Self {
                content_type: self.content_type,
                content_length: self.content_length,
                body,
            };
        }

        let body = futures::stream::try_unfold(
            (self.body, 0u64),
            move |(mut inner, mut total_bytes)| async move {
                match inner.try_next().await? {
                    Some(chunk) => {
                        total_bytes = total_bytes.saturating_add(chunk.len() as u64);

                        if total_bytes > max_bytes {
                            return Err(ObjectStorageError::TooLarge { max_bytes });
                        }

                        Ok(Some((chunk, (inner, total_bytes))))
                    }
                    None => Ok(None),
                }
            },
        )
        .boxed();

        Self {
            content_type: self.content_type,
            content_length: self.content_length,
            body,
        }
    }

    /// Collects all chunks from this stream into a single [`Bytes`] buffer.
    pub async fn collect_bytes(mut self) -> Result<Bytes, ObjectStorageError> {
        let mut buffer = match self
            .content_length
            .and_then(|len| usize::try_from(len).ok())
        {
            Some(capacity) => BytesMut::with_capacity(capacity),
            None => BytesMut::new(),
        };

        while let Some(chunk) = self.body.try_next().await? {
            buffer.extend_from_slice(&chunk);
        }

        Ok(buffer.freeze())
    }
}

impl fmt::Debug for ObjectStream {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ObjectStream")
            .field("content_type", &self.content_type)
            .field("content_length", &self.content_length)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn from_bytes_handles_non_empty_and_empty_payloads() {
        let stream = ObjectStream::from_bytes("image/png", &b"hello"[..]);

        assert_eq!(stream.content_type, "image/png");
        assert_eq!(stream.content_length, Some(5));
        assert_eq!(stream.collect_bytes().await.unwrap().as_ref(), b"hello");

        let empty = ObjectStream::from_bytes("application/octet-stream", Bytes::new());

        assert_eq!(empty.content_length, Some(0));
        assert!(empty.collect_bytes().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn collect_bytes_concatenates_multiple_chunks_and_propagates_errors() {
        let chunks = futures::stream::iter([
            Ok(Bytes::from_static(b"part-1-")),
            Ok(Bytes::from_static(b"part-2")),
        ])
        .boxed();

        let stream = ObjectStream::new("text/plain", None, chunks);

        assert_eq!(
            stream.collect_bytes().await.unwrap().as_ref(),
            b"part-1-part-2"
        );

        let failing = futures::stream::iter([
            Ok(Bytes::from_static(b"ok")),
            Err(ObjectStorageError::Storage(anyhow::anyhow!("io failure"))),
        ])
        .boxed();

        let result = ObjectStream::new("text/plain", None, failing)
            .collect_bytes()
            .await;

        assert!(matches!(result, Err(ObjectStorageError::Storage(_))));
    }

    #[tokio::test]
    async fn with_max_bytes_enforces_exact_and_chunked_limits() {
        let exact = ObjectStream::from_bytes("image/png", &b"12345"[..]).with_max_bytes(5);

        assert_eq!(exact.collect_bytes().await.unwrap().as_ref(), b"12345");

        let declared_oversized =
            ObjectStream::from_bytes("image/png", &b"123456"[..]).with_max_bytes(5);

        assert!(matches!(
            declared_oversized.collect_bytes().await,
            Err(ObjectStorageError::TooLarge { max_bytes: 5 })
        ));

        let chunked_oversized = ObjectStream::new(
            "image/png",
            None,
            futures::stream::iter([
                Ok(Bytes::from_static(b"123")),
                Ok(Bytes::from_static(b"456")),
            ])
            .boxed(),
        )
        .with_max_bytes(5);

        assert!(matches!(
            chunked_oversized.collect_bytes().await,
            Err(ObjectStorageError::TooLarge { max_bytes: 5 })
        ));
    }

    #[test]
    fn debug_formats_metadata_without_consuming_body() {
        let stream = ObjectStream::from_bytes("image/webp", &b"abc"[..]);
        let formatted = format!("{stream:?}");

        assert!(formatted.contains("ObjectStream"));
        assert!(formatted.contains("image/webp"));
        assert!(formatted.contains("Some(3)"));
    }

    #[tokio::test]
    async fn from_reader_streams_bytes_with_declared_length() {
        let cursor = std::io::Cursor::new(b"streamed-payload".to_vec());
        let stream = ObjectStream::from_reader("application/gzip", Some(16), cursor);

        assert_eq!(stream.content_type, "application/gzip");
        assert_eq!(stream.content_length, Some(16));
        assert_eq!(
            stream.collect_bytes().await.unwrap().as_ref(),
            b"streamed-payload"
        );
    }
}

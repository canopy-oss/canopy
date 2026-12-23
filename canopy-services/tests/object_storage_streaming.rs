use std::sync::Arc;

use canopy_services::{
    object_storage::{
        BucketObjectStorage, BucketObjectStorageConfig, DiskObjectStorage, ObjectKey,
        ObjectStorage, ObjectStorageError, ObjectStream,
    },
    user::{UserProfileStorage, UserProfileStorageConfig},
    utils::http::{CanopyHttpClient, HttpConfig},
};
use futures::{StreamExt, TryStreamExt};
use object_store::{memory::InMemory, prefix::PrefixStore};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    task::JoinHandle,
};

struct TestServer {
    origin: String,
    handle: JoinHandle<()>,
}

impl TestServer {
    async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let handle = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };

                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = stream.read(&mut buf).await.unwrap_or(0);
                    let request = String::from_utf8_lossy(&buf[..n]);
                    let path = request
                        .lines()
                        .next()
                        .and_then(|line| line.split_whitespace().nth(1))
                        .unwrap_or("/");

                    match path {
                        "/avatar.png" => {
                            let response = concat!(
                                "HTTP/1.1 200 OK\r\n",
                                "Content-Type: image/png\r\n",
                                "Transfer-Encoding: chunked\r\n",
                                "Connection: close\r\n\r\n",
                                "6\r\nhello-\r\n",
                                "5\r\nworld\r\n",
                                "0\r\n\r\n"
                            );
                            let _ = stream.write_all(response.as_bytes()).await;
                        }
                        "/oversized-chunked" => {
                            let response = concat!(
                                "HTTP/1.1 200 OK\r\n",
                                "Content-Type: image/png\r\n",
                                "Transfer-Encoding: chunked\r\n",
                                "Connection: close\r\n\r\n",
                                "8\r\n12345678\r\n",
                                "8\r\n12345678\r\n",
                                "0\r\n\r\n"
                            );
                            let _ = stream.write_all(response.as_bytes()).await;
                        }
                        _ => {
                            let response = "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                            let _ = stream.write_all(response.as_bytes()).await;
                        }
                    }

                    let _ = stream.shutdown().await;
                });
            }
        });

        Self {
            origin: format!("http://127.0.0.1:{}", addr.port()),
            handle,
        }
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

async fn http_object_stream(client: &CanopyHttpClient, url: &str, max_bytes: u64) -> ObjectStream {
    let response = client.get(url).send().await.unwrap();

    let content_type = response
        .headers()
        .get("content-type")
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();

    let content_length = response.content_length();

    let body = response
        .bytes_stream()
        .map_err(|error| ObjectStorageError::Storage(error.into()))
        .boxed();

    ObjectStream::new(content_type, content_length, body).with_max_bytes(max_bytes)
}

async fn assert_streaming_contract(storage: Arc<dyn ObjectStorage>, server: &TestServer) {
    let client =
        CanopyHttpClient::new(HttpConfig::builder().allow_insecure_loopback(true).build()).unwrap();

    let profile_storage: Arc<dyn ObjectStorage> = Arc::new(UserProfileStorage::new(
        storage,
        UserProfileStorageConfig::default(),
    ));

    let key: ObjectKey = "tenant-1/user-2".parse().unwrap();

    let stream = http_object_stream(&client, &format!("{}/avatar.png", server.origin), 64).await;

    profile_storage.put(&key, stream).await.unwrap();

    let stored = profile_storage.get(&key).await.unwrap().unwrap();

    assert_eq!(stored.content_type, "image/png");
    assert_eq!(stored.content_length, Some(11));

    assert_eq!(
        stored.collect_bytes().await.unwrap().as_ref(),
        b"hello-world"
    );

    let rejected_key: ObjectKey = "tenant-1/rejected".parse().unwrap();

    let oversized =
        http_object_stream(&client, &format!("{}/oversized-chunked", server.origin), 10).await;

    let result = profile_storage.put(&rejected_key, oversized).await;

    assert!(matches!(
        result,
        Err(ObjectStorageError::TooLarge { max_bytes: 10 })
    ));

    assert!(profile_storage.get(&rejected_key).await.unwrap().is_none());
}

#[tokio::test]
async fn disk_object_storage_streams_http_response_and_enforces_max_bytes() {
    let server = TestServer::start().await;
    let dir = tempfile::tempdir().unwrap();

    let storage: Arc<dyn ObjectStorage> =
        Arc::new(DiskObjectStorage::new(dir.path().to_path_buf()));

    assert_streaming_contract(storage, &server).await;

    assert!(dir.path().join("user-profiles/tenant-1/user-2").exists());
}

#[tokio::test]
async fn bucket_object_storage_streams_http_response_and_enforces_max_bytes() {
    let server = TestServer::start().await;
    let backing: Arc<dyn object_store::ObjectStore> = Arc::new(InMemory::new());
    let prefixed = Arc::new(PrefixStore::new(backing.clone(), "canopy"));

    let storage: Arc<dyn ObjectStorage> = Arc::new(BucketObjectStorage::new(
        prefixed,
        BucketObjectStorageConfig::default(),
    ));

    assert_streaming_contract(storage, &server).await;

    let path = object_store::path::Path::from("canopy/user-profiles/tenant-1/user-2");

    assert!(
        object_store::ObjectStore::get(backing.as_ref(), &path)
            .await
            .is_ok()
    );
}

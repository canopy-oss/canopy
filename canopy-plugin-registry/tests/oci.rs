#![cfg(feature = "oci")]

use std::{io::Cursor, time::Duration};

use async_compression::tokio::write::GzipEncoder;

use canopy_plugin_registry::{
    FileStream, InvalidFilePath, PluginConfig, PluginData, PluginIdentity, PluginName,
    PluginPublisher, PluginSource, PluginSourceError,
    oci::{OciRegistry, OciRegistryPluginSource},
};

use futures::{StreamExt, stream};

use oci_client::{
    Client, Reference, RegistryOperation,
    client::{ClientConfig, ClientProtocol, Config, ImageLayer},
    manifest::OciImageManifest,
    secrets::RegistryAuth,
};

use testcontainers::{
    ContainerAsync, GenericImage,
    core::{IntoContainerPort, WaitFor},
    runners::AsyncRunner,
};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::time::{sleep, timeout};
use tokio_util::{bytes::Bytes, io::StreamReader};

async fn registry() -> (ContainerAsync<GenericImage>, String) {
    let container = GenericImage::new("registry", "2.8.3")
        .with_exposed_port(5000.tcp())
        .with_wait_for(WaitFor::message_on_either_std("listening on"))
        .start()
        .await
        .expect("start OCI registry (requires a running Docker daemon)");

    let host = container.get_host().await.unwrap();
    let port = container.get_host_port_ipv4(5000.tcp()).await.unwrap();
    let address = format!("{host}:{port}");

    let reference = Reference::with_tag(
        address.clone(),
        "test/readiness".to_owned(),
        "latest".to_owned(),
    );

    // The listening log may precede host-port forwarding readiness.
    timeout(Duration::from_secs(30), async {
        let client = client();

        loop {
            if client
                .auth(
                    &reference,
                    &RegistryAuth::Anonymous,
                    RegistryOperation::Pull,
                )
                .await
                .is_ok()
            {
                break;
            }

            sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("OCI registry API startup timed out");

    (container, address)
}

fn client() -> Client {
    Client::new(ClientConfig {
        protocol: ClientProtocol::Http,
        ..Default::default()
    })
}

fn source(read_addresses: &[&str], write_address: &str) -> OciRegistryPluginSource {
    OciRegistryPluginSource::new(
        read_addresses
            .iter()
            .map(|address| OciRegistry::new(*address, RegistryAuth::Anonymous).unwrap())
            .collect(),
        OciRegistry::new(write_address, RegistryAuth::Anonymous).unwrap(),
        client(),
    )
}

fn identity(version: &str) -> PluginIdentity {
    PluginIdentity {
        name: PluginName::new("tomleavy/myplugin").unwrap(),
        version: version.parse().unwrap(),
    }
}

fn file(path: &str, content: Vec<u8>) -> FileStream {
    FileStream {
        path: path.parse().unwrap(),
        size: content.len() as u64,
        reader: Box::new(Cursor::new(content)),
    }
}

fn package(files: Vec<Result<FileStream, PluginSourceError>>) -> PluginData {
    PluginData {
        config: PluginConfig {},
        files: stream::iter(files).boxed(),
    }
}

async fn contents(mut data: PluginData) -> Vec<(String, Vec<u8>)> {
    assert_eq!(
        serde_json::to_value(data.config).unwrap(),
        serde_json::json!({})
    );

    let mut result = Vec::new();

    while let Some(file) = data.files.next().await {
        let mut file = file.unwrap();
        let mut bytes = Vec::new();
        file.reader.read_to_end(&mut bytes).await.unwrap();

        assert_eq!(file.size, bytes.len() as u64);
        result.push((file.path.to_string(), bytes));
    }

    result
}

#[tokio::test]
async fn publishes_pulls_and_copies_between_registries() {
    timeout(Duration::from_secs(120), async {
        let (_first_container, first_address) = registry().await;
        let (_second_container, second_address) = registry().await;
        let publisher = source(&[], &first_address);
        let copier = source(&[&first_address], &second_address);
        let destination = source(&[&second_address], &second_address);
        let identity = identity("1.0.0");

        // Incompressible data larger than the pipe buffer exercises multiple
        // upload chunks and backpressure, along with tar block boundaries.
        let mut state = 42u32;

        let bytes: Vec<u8> = (0..262_145)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                state as u8
            })
            .collect();

        let expected = vec![
            ("plugin.wasm".to_owned(), bytes),
            ("assets/message.txt".to_owned(), b"hello plugin".to_vec()),
            ("empty".to_owned(), vec![]),
        ];

        let data = package(
            expected
                .iter()
                .map(|(path, bytes)| Ok(file(path, bytes.clone())))
                .collect(),
        );

        publisher.write(&identity, data).await.unwrap();

        assert_eq!(
            contents(copier.fetch(&identity).await.unwrap()).await,
            expected
        );

        assert!(matches!(
            destination.fetch(&identity).await,
            Err(PluginSourceError::PluginUnavailable)
        ));

        let data = copier.fetch(&identity).await.unwrap();
        copier.write(&identity, data).await.unwrap();

        assert_eq!(
            contents(destination.fetch(&identity).await.unwrap()).await,
            expected
        );

        let reference: Reference =
            format!("{second_address}/{}:{}", identity.name, identity.version)
                .parse()
                .unwrap();

        let (manifest, _) = client()
            .pull_image_manifest(&reference, &RegistryAuth::Anonymous)
            .await
            .unwrap();

        assert_eq!(
            manifest.artifact_type.as_deref(),
            Some("application/vnd.canopy.plugin.v1")
        );

        assert_eq!(
            manifest.config.media_type,
            "application/vnd.canopy.plugin.config.v1+json"
        );

        assert_eq!(manifest.layers.len(), 1);

        assert_eq!(
            manifest.layers[0].media_type,
            "application/vnd.oci.image.layer.v1.tar+gzip"
        );

        assert!(manifest.layers[0].size > 64 * 1024);
    })
    .await
    .expect("publish/pull integration test timed out");
}

#[tokio::test]
async fn invalid_packages_do_not_publish_a_manifest() {
    timeout(Duration::from_secs(120), async {
        let (_container, address) = registry().await;
        let source = source(&[&address], &address);
        let mut short = file("short", vec![1, 2]);
        short.size = 3;
        let mut long = file("long", vec![1, 2]);
        long.size = 1;

        let broken_reader = FileStream {
            path: "broken".parse().unwrap(),
            size: 1,
            reader: Box::new(StreamReader::new(stream::iter(vec![Err::<Bytes, _>(
                std::io::Error::other("reader failed"),
            )]))),
        };

        let cases = vec![
            vec![Ok(short)],
            vec![Ok(long)],
            vec![Ok(file("duplicate", vec![])), Ok(file("duplicate", vec![]))],
            vec![Ok(broken_reader)],
            vec![Err(std::io::Error::other("file stream failed").into())],
            vec![
                Ok(file("before_failure", vec![42; 262_145])),
                Err(std::io::Error::other("later file stream failed").into()),
            ],
        ];

        for (index, files) in cases.into_iter().enumerate() {
            let identity = identity(&format!("invalid-{index}"));

            assert!(source.write(&identity, package(files)).await.is_err());

            assert!(matches!(
                source.fetch(&identity).await,
                Err(PluginSourceError::PluginUnavailable)
            ));
        }

        // The same registry and client remain usable after failed writes.
        let identity = identity("empty");
        source.write(&identity, package(vec![])).await.unwrap();

        assert!(
            contents(source.fetch(&identity).await.unwrap())
                .await
                .is_empty()
        );
    })
    .await
    .expect("invalid package integration test timed out");
}

#[tokio::test]
async fn rejects_invalid_paths_in_pulled_archives() {
    timeout(Duration::from_secs(120), async {
        let (_container, address) = registry().await;
        let source = source(&[&address], &address);

        for (index, path) in ["../escape", "/absolute", "C:\\escape"].iter().enumerate() {
            let identity = identity(&format!("unsafe-path-{index}"));
            let mut header = tokio_tar::Header::new_gnu();
            header.set_size(0);
            header.set_mode(0o644);
            header.set_mtime(0);
            header.set_entry_type(tokio_tar::EntryType::Regular);

            // Bypass tar's path setter to simulate a package from an untrusted
            // publisher. Our typed write API cannot construct these paths.
            header.as_mut_bytes()[..path.len()].copy_from_slice(path.as_bytes());
            header.set_cksum();

            let mut encoder = GzipEncoder::new(Vec::new());
            encoder.write_all(header.as_bytes()).await.unwrap();
            encoder.write_all(&[0; 1024]).await.unwrap();
            encoder.shutdown().await.unwrap();
            let layers = [ImageLayer::oci_v1_gzip(encoder.into_inner(), None)];

            let config = Config::new(
                serde_json::to_vec(&PluginConfig {}).unwrap(),
                "application/vnd.canopy.plugin.config.v1+json".to_owned(),
                None,
            );

            let mut manifest = OciImageManifest::build(&layers, &config, None);
            manifest.artifact_type = Some("application/vnd.canopy.plugin.v1".to_owned());

            let reference = Reference::with_tag(
                address.clone(),
                identity.name.as_str().to_owned(),
                identity.version.as_str().to_owned(),
            );

            client()
                .push(
                    &reference,
                    &layers,
                    config,
                    &RegistryAuth::Anonymous,
                    Some(manifest),
                )
                .await
                .unwrap();

            let mut data = source.fetch(&identity).await.unwrap();
            let result = data.files.next().await.expect("archive has an entry");

            assert!(
                matches!(
                    result,
                    Err(PluginSourceError::EngineError(error))
                        if error.chain().any(|cause| cause.is::<InvalidFilePath>())
                ),
                "expected path validation to reject archive path: {path}"
            );
        }
    })
    .await
    .expect("invalid archive path integration test timed out");
}

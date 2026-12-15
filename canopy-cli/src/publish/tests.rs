use std::{path::PathBuf, sync::Arc};

use canopy_plugin_registry::{
    MockPluginPublisher, PluginConfig, PluginData, PluginFilePath, PluginIdentity,
};
use futures::{StreamExt, stream};
use mockall::predicate::*;

use super::*;
use crate::package::{BuildManifest, MockPluginPackageStore};

fn sample_request() -> PublishRequest {
    PublishRequest {
        directory: PathBuf::from("demo.plugin"),
        reference: "localhost:5000/test/plugin:1.0.0".parse().unwrap(),
        plain_http: true,
    }
}

fn sample_files() -> Vec<(PluginFilePath, PathBuf)> {
    vec![
        (
            PluginFilePath::new("index.html").unwrap(),
            PathBuf::from("demo.plugin/files/index.html"),
        ),
        (
            PluginFilePath::server_module(),
            PathBuf::from("demo.plugin/files/server.wasm"),
        ),
    ]
}

fn empty_plugin_data() -> PluginData {
    PluginData {
        config: PluginConfig {},
        files: stream::empty().boxed(),
    }
}

#[tokio::test]
async fn publishes_valid_plugin_directory() {
    let request = sample_request();
    let expected_identity = request.reference.identity().clone();
    let manifest = BuildManifest::from(expected_identity.clone());

    let mut packages = MockPluginPackageStore::new();

    packages
        .expect_read_manifest()
        .with(eq(PathBuf::from("demo.plugin")))
        .times(1)
        .returning(move |_| Ok(manifest.clone()));

    packages
        .expect_list_files()
        .with(eq(PathBuf::from("demo.plugin/files")))
        .times(1)
        .returning(|_| Ok(sample_files()));

    packages
        .expect_open_plugin_data()
        .times(1)
        .returning(|_| empty_plugin_data());

    let mut publisher = MockPluginPublisher::new();

    publisher
        .expect_write()
        .withf(move |identity, _| *identity == expected_identity)
        .times(1)
        .returning(|_, _| Ok(()));

    let publisher: Arc<dyn PluginPublisher> = Arc::new(publisher);
    let mut factory = MockPublisherFactory::new();

    factory
        .expect_create()
        .with(eq(request.reference.clone()), eq(true))
        .times(1)
        .returning(move |_, _| Ok(Arc::clone(&publisher)));

    let service = PluginPublishService::new(Arc::new(packages), Arc::new(factory));

    service.publish(&request).await.unwrap();
}

#[tokio::test]
async fn rejects_manifest_identity_mismatch() {
    let request = sample_request();

    let mismatched = BuildManifest::from(PluginIdentity::new(
        "test/plugin".parse().unwrap(),
        "2.0.0".parse().unwrap(),
    ));

    let mut packages = MockPluginPackageStore::new();

    packages
        .expect_read_manifest()
        .times(1)
        .returning(move |_| Ok(mismatched.clone()));

    let service =
        PluginPublishService::new(Arc::new(packages), Arc::new(MockPublisherFactory::new()));

    let error = service.publish(&request).await.unwrap_err();

    assert!(matches!(error, PluginPublishError::IdentityMismatch));
}

#[tokio::test]
async fn rejects_missing_index_html() {
    let request = sample_request();
    let manifest = BuildManifest::from(request.reference.identity().clone());

    let mut packages = MockPluginPackageStore::new();

    packages
        .expect_read_manifest()
        .times(1)
        .returning(move |_| Ok(manifest.clone()));

    packages.expect_list_files().times(1).returning(|_| {
        Ok(vec![(
            PluginFilePath::server_module(),
            PathBuf::from("demo.plugin/files/server.wasm"),
        )])
    });

    let service =
        PluginPublishService::new(Arc::new(packages), Arc::new(MockPublisherFactory::new()));

    let error = service.publish(&request).await.unwrap_err();

    assert!(matches!(error, PluginPublishError::MissingIndexHtml));
}

#[tokio::test]
async fn rejects_missing_server_module() {
    let request = sample_request();
    let manifest = BuildManifest::from(request.reference.identity().clone());

    let mut packages = MockPluginPackageStore::new();

    packages
        .expect_read_manifest()
        .times(1)
        .returning(move |_| Ok(manifest.clone()));

    packages.expect_list_files().times(1).returning(|_| {
        Ok(vec![(
            PluginFilePath::new("index.html").unwrap(),
            PathBuf::from("demo.plugin/files/index.html"),
        )])
    });

    let service =
        PluginPublishService::new(Arc::new(packages), Arc::new(MockPublisherFactory::new()));

    let error = service.publish(&request).await.unwrap_err();

    assert!(matches!(error, PluginPublishError::MissingServerModule));
}

#[tokio::test]
async fn propagates_publisher_errors() {
    let request = sample_request();
    let manifest = BuildManifest::from(request.reference.identity().clone());

    let mut packages = MockPluginPackageStore::new();

    packages
        .expect_read_manifest()
        .times(1)
        .returning(move |_| Ok(manifest.clone()));

    packages
        .expect_list_files()
        .times(1)
        .returning(|_| Ok(sample_files()));

    packages
        .expect_open_plugin_data()
        .times(1)
        .returning(|_| empty_plugin_data());

    let mut publisher = MockPluginPublisher::new();

    publisher
        .expect_write()
        .times(1)
        .returning(|_, _| Err(PluginSourceError::PluginUnavailable));

    let publisher: Arc<dyn PluginPublisher> = Arc::new(publisher);
    let mut factory = MockPublisherFactory::new();

    factory
        .expect_create()
        .times(1)
        .returning(move |_, _| Ok(Arc::clone(&publisher)));

    let service = PluginPublishService::new(Arc::new(packages), Arc::new(factory));

    let error = service.publish(&request).await.unwrap_err();

    assert!(matches!(
        error,
        PluginPublishError::Publish(PluginSourceError::PluginUnavailable)
    ));
}

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use canopy_plugin_registry::{PluginFilePath, PluginPublisher, PluginSourceError};

use crate::package::{PluginPackageError, PluginPackageStore};

pub mod oci;
pub mod reference;
#[cfg(test)]
mod tests;

pub use oci::OciPublisherFactory;
pub use reference::{InvalidPublishReference, PublishReference};

/// Input parameters for [`PluginPublishService::publish`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublishRequest {
    pub directory: PathBuf,
    pub reference: PublishReference,
    pub plain_http: bool,
}

/// Errors returned when constructing a [`PluginPublisher`].
#[derive(Debug, thiserror::Error)]
pub enum PublisherFactoryError {
    #[error("failed to create plugin publisher: {0}")]
    Create(#[source] anyhow::Error),
}

/// Constructs a [`PluginPublisher`] for a target [`PublishReference`].
#[cfg_attr(any(test, feature = "mock"), mockall::automock)]
pub trait PublisherFactory: Send + Sync {
    fn create(
        &self,
        reference: &PublishReference,
        plain_http: bool,
    ) -> Result<Arc<dyn PluginPublisher>, PublisherFactoryError>;
}

/// Errors returned by [`PluginPublishService`].
#[derive(Debug, thiserror::Error)]
pub enum PluginPublishError {
    #[error(
        "publish identity must match the build's name and version (browser asset paths are fixed at build time)"
    )]
    IdentityMismatch,
    #[error("plugin is missing index.html")]
    MissingIndexHtml,
    #[error("plugin is missing server.wasm")]
    MissingServerModule,
    #[error(transparent)]
    Package(#[from] PluginPackageError),
    #[error(transparent)]
    PublisherFactory(#[from] PublisherFactoryError),
    #[error(transparent)]
    Publish(#[from] PluginSourceError),
}

/// Validates a built plugin directory and publishes it to a registry.
pub struct PluginPublishService {
    packages: Arc<dyn PluginPackageStore>,
    publishers: Arc<dyn PublisherFactory>,
}

impl PluginPublishService {
    pub fn new(
        packages: Arc<dyn PluginPackageStore>,
        publishers: Arc<dyn PublisherFactory>,
    ) -> Self {
        Self {
            packages,
            publishers,
        }
    }

    pub async fn publish(&self, request: &PublishRequest) -> Result<(), PluginPublishError> {
        let identity = request.reference.identity();
        let manifest = self.packages.read_manifest(&request.directory).await?;

        if manifest.identity != *identity {
            return Err(PluginPublishError::IdentityMismatch);
        }

        let files = self.packages.list_files(&request.directory.join("files"))?;

        if !files
            .iter()
            .any(|(path, _)| path.as_path() == Path::new("index.html"))
        {
            return Err(PluginPublishError::MissingIndexHtml);
        }

        if !files
            .iter()
            .any(|(path, _)| *path == PluginFilePath::server_module())
        {
            return Err(PluginPublishError::MissingServerModule);
        }

        let data = self.packages.open_plugin_data(files);
        let publisher = self
            .publishers
            .create(&request.reference, request.plain_http)?;

        publisher.write(identity, data).await?;

        Ok(())
    }
}

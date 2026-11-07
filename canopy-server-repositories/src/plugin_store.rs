use async_trait::async_trait;
use std::pin::Pin;
use tokio::io::AsyncRead;

#[derive(Clone, Debug)]
pub struct PluginMetadata {
    pub name: String,
    pub version: String,
    pub digest: String,
    pub asset_base_path: String,
    pub server_component: String,
}

#[derive(Clone, Debug)]
pub struct PluginAsset {
    pub plugin: PluginMetadata,
    pub path: String,
    pub size: u64,
    pub digest: String,
}

pub type AssetReader = Pin<Box<dyn AsyncRead + Send + Sync>>;

#[derive(Debug, thiserror::Error)]
pub enum PluginRepositoryError {
    #[error("plugin storage engine error: {0}")]
    EngineError(anyhow::Error),
}

#[async_trait]
pub trait PluginRepository: Send + Sync {
    async fn root(&self) -> Result<PluginMetadata, PluginRepositoryError>;
    async fn asset(
        &self,
        name: &str,
        version: &str,
        path: &str,
    ) -> Result<Option<PluginAsset>, PluginRepositoryError>;
    async fn open(
        &self,
        name: &str,
        version: &str,
        path: &str,
    ) -> Result<Option<AssetReader>, PluginRepositoryError>;
}

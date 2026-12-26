use async_trait::async_trait;
use canopy_protocol::{PluginFilePath, PluginName};

pub(crate) mod http;

/// Errors returned by [`PluginFileClient`].
#[derive(Debug, thiserror::Error)]
pub enum PluginFileError {
    #[error("authentication failed: {0}")]
    Unauthorized(#[source] anyhow::Error),
    #[error("plugin file request failed: {0}")]
    Network(#[source] anyhow::Error),
    #[error("server returned error ({status}): {message}")]
    Server { status: u16, message: String },
}

/// Outbound port for downloading static plugin files and constructing plugin asset base URLs.
#[cfg_attr(any(test, feature = "mock"), mockall::automock)]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
pub trait PluginFileClient: Send + Sync + 'static {
    async fn get_plugin_asset(
        &self,
        name: &PluginName,
        file_path: &PluginFilePath,
    ) -> Result<Option<Vec<u8>>, PluginFileError>;

    fn plugin_asset_base_url(&self, name: &PluginName) -> String;
}

use std::sync::Arc;

use canopy_plugin_cache::{
    PluginCache, PluginCacheError, PluginFilePath, PluginIdentity, PluginName, PluginVersion,
};
use tokio::io::AsyncRead;

const ASSET_CACHE_CONTROL: &str = "public, max-age=31536000, immutable";
const ASSET_CSP: &str = "sandbox; default-src 'none'";

pub struct PluginAssetService {
    plugins: Arc<dyn PluginCache>,
}

pub struct AssetRequest<'a> {
    pub name: &'a str,
    pub version: &'a str,
    pub path: &'a str,
}

pub struct AssetResponse {
    pub body: Box<dyn AsyncRead + Send + Unpin>,
    pub content_type: String,
    pub cache_control: &'static str,
    pub content_security_policy: &'static str,
}

#[derive(Debug, thiserror::Error)]
pub enum PluginAssetsServiceError {
    #[error("plugin asset not found")]
    NotFound,
    #[error(transparent)]
    Repository(#[from] PluginCacheError),
}

impl PluginAssetService {
    pub fn new(plugins: Arc<dyn PluginCache>) -> Self {
        Self { plugins }
    }

    pub async fn file(
        &self,
        request: AssetRequest<'_>,
    ) -> Result<AssetResponse, PluginAssetsServiceError> {
        let path = PluginFilePath::new(request.path)
            .map_err(|_| PluginAssetsServiceError::NotFound)?;

        if path == PluginFilePath::server_module() || path.as_path().starts_with("_server") {
            return Err(PluginAssetsServiceError::NotFound);
        }

        let plugin = PluginIdentity {
            name: PluginName::new(request.name).map_err(|_| PluginAssetsServiceError::NotFound)?,
            version: PluginVersion::new(request.version)
                .map_err(|_| PluginAssetsServiceError::NotFound)?,
        };

        let body = self
            .plugins
            .open(&plugin, &path)
            .await
            .map_err(|error| match error {
                PluginCacheError::PluginUnavailable => PluginAssetsServiceError::NotFound,
                error => PluginAssetsServiceError::Repository(error),
            })?
            .ok_or(PluginAssetsServiceError::NotFound)?;

        Ok(AssetResponse {
            body,
            content_type: mime_guess::from_path(path.as_path())
                .first_or_octet_stream()
                .to_string(),
            cache_control: ASSET_CACHE_CONTROL,
            content_security_policy: ASSET_CSP,
        })
    }
}

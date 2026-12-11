use std::sync::Arc;

use canopy_plugin_cache::{
    PluginCache, PluginCacheError, PluginFilePath, PluginIdentity, PluginName, PluginVersion,
};
use tokio::io::AsyncRead;

pub struct PluginAssetService {
    plugins: Arc<dyn PluginCache>,
    public_origin: Option<String>,
}

pub struct AssetRequest<'a> {
    pub name: &'a str,
    pub version: &'a str,
    pub path: Option<&'a str>,
    pub host: Option<&'a str>,
}

pub struct AssetResponse {
    pub body: Box<dyn AsyncRead + Send + Unpin>,
    pub content_type: String,
    pub cache_control: &'static str,
    pub content_security_policy: String,
    pub document: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum PluginAssetsServiceError {
    #[error("plugin asset not found")]
    NotFound,
    #[error("invalid host")]
    InvalidHost,
    #[error(transparent)]
    Repository(#[from] PluginCacheError),
}

impl PluginAssetService {
    pub fn new(plugins: Arc<dyn PluginCache>, public_origin: Option<String>) -> Self {
        Self {
            plugins,
            public_origin,
        }
    }

    pub async fn file(
        &self,
        request: AssetRequest<'_>,
    ) -> Result<AssetResponse, PluginAssetsServiceError> {
        let document = request.path.is_none();
        let path = request.path.unwrap_or("index.html");
        let path = PluginFilePath::new(path).map_err(|_| PluginAssetsServiceError::NotFound)?;

        if path == PluginFilePath::server_module() || path.as_path().starts_with("_server") {
            return Err(PluginAssetsServiceError::NotFound);
        }

        let plugin = PluginIdentity {
            name: PluginName::new(request.name).map_err(|_| PluginAssetsServiceError::NotFound)?,
            version: PluginVersion::new(request.version)
                .map_err(|_| PluginAssetsServiceError::NotFound)?,
        };

        let prefix = format!("/plugins/{}/{}/files", plugin.name, plugin.version);

        let policy = if document {
            self.document_policy(&prefix, request.host)?
        } else {
            "sandbox; default-src 'none'".into()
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
            cache_control: if document {
                "no-store"
            } else {
                "public, max-age=31536000, immutable"
            },
            content_security_policy: policy,
            document,
        })
    }

    fn document_policy(
        &self,
        prefix: &str,
        host: Option<&str>,
    ) -> Result<String, PluginAssetsServiceError> {
        let (asset_source, frame_source) = if let Some(origin) = &self.public_origin {
            (format!("{origin}{prefix}/"), format!("{origin}/plugins/"))
        } else {
            let host = host
                .filter(|host| {
                    !host.is_empty()
                        && host
                            .bytes()
                            .all(|byte| byte.is_ascii_alphanumeric() || b".:-[]".contains(&byte))
                })
                .ok_or(PluginAssetsServiceError::InvalidHost)?;

            (
                format!("http://{host}{prefix}/ https://{host}{prefix}/"),
                format!("http://{host}/plugins/ https://{host}/plugins/"),
            )
        };

        // Omit frame-ancestors so sandboxed plugin parents with opaque origins can embed children.
        Ok(format!(
            "sandbox allow-scripts allow-forms; default-src 'none'; script-src 'unsafe-inline' {asset_source} 'wasm-unsafe-eval'; connect-src {asset_source}; style-src {asset_source} 'unsafe-inline'; img-src {asset_source} data: blob:; font-src {asset_source} data:; media-src {asset_source}; frame-src {frame_source}; worker-src 'none'; base-uri 'none'; form-action 'none'"
        ))
    }
}

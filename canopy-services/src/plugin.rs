use canopy_server_repositories::plugin_store::{
    AssetReader, PluginRepository, PluginRepositoryError,
};

pub struct PluginService {
    plugins: Box<dyn PluginRepository>,
    public_origin: Option<String>,
}

pub struct AssetRequest<'a> {
    pub name: &'a str,
    pub version: &'a str,
    pub path: Option<&'a str>,
    pub host: Option<&'a str>,
    pub if_none_match: Option<&'a str>,
}

pub struct AssetResponse {
    /// None means the client's cached representation is current.
    pub body: Option<AssetReader>,
    pub content_type: String,
    pub size: u64,
    pub etag: String,
    pub cache_control: &'static str,
    pub content_security_policy: String,
    pub document: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum PluginServiceError {
    #[error("plugin asset not found")]
    NotFound,
    #[error("invalid host")]
    InvalidHost,
    #[error(transparent)]
    Repository(#[from] PluginRepositoryError),
}

impl PluginService {
    pub fn new(plugins: Box<dyn PluginRepository>, public_origin: Option<String>) -> Self {
        Self {
            plugins,
            public_origin,
        }
    }

    pub async fn file(
        &self,
        request: AssetRequest<'_>,
    ) -> Result<AssetResponse, PluginServiceError> {
        let document = request.path.is_none();
        let path = request.path.unwrap_or("index.html");
        if path == "_server" || path.starts_with("_server/") {
            return Err(PluginServiceError::NotFound);
        }

        let asset = self
            .plugins
            .asset(request.name, request.version, path)
            .await?
            .ok_or(PluginServiceError::NotFound)?;
        let policy = if document {
            self.document_policy(&asset.plugin.asset_base_path, request.host)?
        } else {
            "sandbox; default-src 'none'".into()
        };
        let etag = format!("\"{}\"", asset.digest);
        let matches = request.if_none_match.is_some_and(|value| {
            value
                .split(',')
                .any(|value| value.trim().trim_start_matches("W/") == etag || value.trim() == "*")
        });
        let body = if matches {
            None
        } else {
            Some(
                self.plugins
                    .open(request.name, request.version, path)
                    .await?
                    .ok_or(PluginServiceError::NotFound)?,
            )
        };
        Ok(AssetResponse {
            body,
            content_type: mime_guess::from_path(path)
                .first_or_octet_stream()
                .to_string(),
            size: asset.size,
            etag,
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
    ) -> Result<String, PluginServiceError> {
        let asset_source = if let Some(origin) = &self.public_origin {
            format!("{origin}{prefix}/")
        } else {
            let host = host
                .filter(|host| {
                    !host.is_empty()
                        && host
                            .bytes()
                            .all(|byte| byte.is_ascii_alphanumeric() || b".:-[]".contains(&byte))
                })
                .ok_or(PluginServiceError::InvalidHost)?;
            format!("http://{host}{prefix}/ https://{host}{prefix}/")
        };
        Ok(format!(
            "sandbox allow-scripts; default-src 'none'; script-src 'unsafe-inline' {asset_source} 'wasm-unsafe-eval'; connect-src {asset_source}; style-src {asset_source} 'unsafe-inline'; img-src {asset_source} data: blob:; font-src {asset_source} data:; media-src {asset_source}; frame-src 'none'; worker-src 'none'; frame-ancestors 'self'; base-uri 'none'; form-action 'none'"
        ))
    }
}

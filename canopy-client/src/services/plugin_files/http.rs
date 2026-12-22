use async_trait::async_trait;
use canopy_protocol::{PluginFilePath, PluginIdentity};
use url::Url;

use super::{PluginFileClient, PluginFileError};
use crate::services::auth::ServerOrigin;

/// HTTP [`PluginFileClient`] backed by `reqwest`.
#[derive(Clone)]
pub struct HttpPluginFileClient {
    http: reqwest::Client,
    server: ServerOrigin,
}

impl HttpPluginFileClient {
    /// Creates an [`HttpPluginFileClient`] using the given `reqwest::Client` and server origin.
    pub fn new(http: reqwest::Client, server: ServerOrigin) -> Self {
        Self { http, server }
    }

    fn endpoint(&self, segments: &[&str]) -> Url {
        let mut url = Url::parse(self.server.as_str()).expect("validated ServerOrigin URL");

        {
            let mut path = url
                .path_segments_mut()
                .expect("HTTP(S) ServerOrigin supports path segments");

            path.pop_if_empty();

            for segment in segments {
                path.push(segment);
            }
        }

        url
    }
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
impl PluginFileClient for HttpPluginFileClient {
    async fn get_plugin_asset(
        &self,
        identity: &PluginIdentity,
        file_path: &PluginFilePath,
    ) -> Result<Option<Vec<u8>>, PluginFileError> {
        let path_str = file_path.as_path().to_string_lossy();

        let mut segments = vec!["plugins"];
        segments.extend(identity.name.as_str().split('/'));
        segments.push(identity.version.as_str());
        segments.push("files");
        segments.extend(path_str.split('/'));

        let url = self.endpoint(&segments);

        let response = self
            .http
            .get(url)
            .send()
            .await
            .map_err(|err| PluginFileError::Network(err.into()))?;

        if response.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(None);
        }

        if !response.status().is_success() {
            let status = response.status().as_u16();
            let message = response.text().await.unwrap_or_default();

            return Err(PluginFileError::Server { status, message });
        }

        let bytes = response
            .bytes()
            .await
            .map_err(|err| PluginFileError::Network(err.into()))?
            .to_vec();

        Ok(Some(bytes))
    }

    fn plugin_asset_base_url(&self, identity: &PluginIdentity) -> String {
        let mut segments = vec!["plugins"];
        segments.extend(identity.name.as_str().split('/'));
        segments.push(identity.version.as_str());
        segments.push("files");

        let url = self.endpoint(&segments);

        format!("{}/", url.as_str().trim_end_matches('/'))
    }
}

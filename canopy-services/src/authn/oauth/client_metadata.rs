use async_trait::async_trait;
use oauth_as::ClientIdUrl;
use openidconnect::reqwest;

use crate::utils::http::CanopyHttpClient;

#[derive(Debug, thiserror::Error)]
pub enum ClientMetadataResolverError {
    #[error("failed to fetch client metadata document")]
    FetchFailed,
    #[error("invalid client metadata response")]
    InvalidResponse,
}

/// Fetches raw Client ID Metadata Document JSON bytes for a validated `ClientIdUrl`.
#[cfg_attr(any(test, feature = "mock"), mockall::automock)]
#[async_trait]
pub trait ClientMetadataResolver: Send + Sync {
    async fn fetch(
        &self,
        url: &ClientIdUrl,
        max_bytes: usize,
    ) -> Result<Vec<u8>, ClientMetadataResolverError>;
}

/// Fetches raw Client ID Metadata Document JSON bytes over HTTP(S) using [`CanopyHttpClient`].
pub struct HttpClientMetadataResolver {
    client: CanopyHttpClient,
}

impl HttpClientMetadataResolver {
    pub fn new(client: CanopyHttpClient) -> Self {
        Self { client }
    }
}

#[async_trait]
impl ClientMetadataResolver for HttpClientMetadataResolver {
    async fn fetch(
        &self,
        url: &ClientIdUrl,
        max_bytes: usize,
    ) -> Result<Vec<u8>, ClientMetadataResolverError> {
        let mut response = self
            .client
            .get(url.as_str())
            .header(reqwest::header::ACCEPT, "application/json")
            .send()
            .await
            .map_err(|_| ClientMetadataResolverError::FetchFailed)?;

        if response.status() != reqwest::StatusCode::OK {
            return Err(ClientMetadataResolverError::FetchFailed);
        }

        let is_json = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .is_some_and(|content_type| {
                content_type
                    .split(';')
                    .next()
                    .unwrap_or_default()
                    .trim()
                    .eq_ignore_ascii_case("application/json")
            });

        if !is_json {
            return Err(ClientMetadataResolverError::InvalidResponse);
        }

        if let Some(len) = response.content_length()
            && len as usize > max_bytes
        {
            return Err(ClientMetadataResolverError::InvalidResponse);
        }

        let mut buffer = Vec::new();

        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| ClientMetadataResolverError::FetchFailed)?
        {
            if buffer.len().saturating_add(chunk.len()) > max_bytes {
                return Err(ClientMetadataResolverError::InvalidResponse);
            }

            buffer.extend_from_slice(&chunk);
        }

        Ok(buffer)
    }
}

//! The Canopy HTTP client generated from the workspace OpenAPI document.

use std::{fmt, sync::Arc};

use async_trait::async_trait;

include!(concat!(env!("OUT_DIR"), "/client.rs"));

/// Outbound port providing an optional HTTP `Authorization` header value for API requests.
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
pub trait AuthHeaderProvider: Send + Sync + 'static {
    /// Returns the `Authorization` header value to attach to an outbound request, if any.
    async fn authorization_header(&self) -> Result<Option<String>, String>;
}

/// Request hook state carried by [`Client`] for dynamic authorization headers.
#[derive(Clone, Default)]
pub struct AuthHook {
    provider: Option<Arc<dyn AuthHeaderProvider>>,
}

impl fmt::Debug for AuthHook {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AuthHook")
            .field("configured", &self.provider.is_some())
            .finish()
    }
}

impl AuthHook {
    /// Creates an [`AuthHook`] backed by `provider`.
    pub fn new(provider: Arc<dyn AuthHeaderProvider>) -> Self {
        Self {
            provider: Some(provider),
        }
    }
}

impl ClientHooks<AuthHook> for Client {
    async fn pre<E>(
        &self,
        request: &mut reqwest::Request,
        _info: &OperationInfo,
    ) -> Result<(), Error<E>> {
        let Some(provider) = &self.inner().provider else {
            return Ok(());
        };

        let Some(value) = provider
            .authorization_header()
            .await
            .map_err(Error::Custom)?
        else {
            return Ok(());
        };

        let mut header = reqwest::header::HeaderValue::from_str(&value)
            .map_err(|err| Error::Custom(format!("invalid authorization header: {err}")))?;

        header.set_sensitive(true);

        request
            .headers_mut()
            .insert(reqwest::header::AUTHORIZATION, header);

        Ok(())
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use reqwest::{StatusCode, header::HeaderMap};

    use super::*;

    #[tokio::test]
    async fn mock_canopy_api_supports_generated_operations() {
        let mut api = MockCanopyApi::new();

        api.expect_health().returning(|| {
            Ok(ResponseValue::new(
                types::HealthResponse {
                    status: "ok".to_owned(),
                },
                StatusCode::OK,
                HeaderMap::new(),
            ))
        });

        let response = api.health().await.unwrap();

        assert_eq!(response.status, "ok");
    }
}

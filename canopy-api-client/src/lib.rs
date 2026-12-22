//! The Canopy HTTP client generated from the workspace OpenAPI document.

use std::{fmt, sync::Arc};

use async_trait::async_trait;

include!(concat!(env!("OUT_DIR"), "/client.rs"));

impl fmt::Display for types::PluginStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for types::PluginStatus {}

impl From<types::RpcResponse> for Result<serde_json::Value, types::PluginStatus> {
    fn from(value: types::RpcResponse) -> Self {
        match value {
            types::RpcResponse::Ok { data } => Ok(data),
            types::RpcResponse::Error { error } => Err(error),
        }
    }
}

impl types::RpcResponse {
    /// Converts this response envelope into a `Result` carrying either the JSON payload or a [`types::PluginStatus`].
    pub fn into_result(self) -> Result<serde_json::Value, types::PluginStatus> {
        self.into()
    }
}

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

    #[test]
    fn converts_rpc_response_variants_into_result() {
        let ok = types::RpcResponse::Ok {
            data: serde_json::json!({ "id": 1 }),
        };

        assert_eq!(ok.into_result().unwrap(), serde_json::json!({ "id": 1 }));

        let err = types::RpcResponse::Error {
            error: types::PluginStatus {
                code: types::RpcCode::Conflict,
                message: "already exists".to_owned(),
                details: Some(serde_json::json!({ "key": "k" })),
            },
        };

        let error = err.into_result().unwrap_err();

        assert_eq!(error.code, types::RpcCode::Conflict);
        assert_eq!(error.message, "already exists");
        assert_eq!(error.to_string(), "already exists");
        assert_eq!(error.details, Some(serde_json::json!({ "key": "k" })));
    }
}

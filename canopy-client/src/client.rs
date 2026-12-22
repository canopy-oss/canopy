use std::sync::Arc;

use async_trait::async_trait;
use canopy_api_client::{AuthHeaderProvider, AuthHook, CanopyApi, types as api_types};
use canopy_protocol::{PluginFilePath, PluginIdentity, PluginInstanceId, rpc::RpcError};
use uuid::Uuid;

use crate::{
    rpc::{RpcRequest, RpcResponse},
    services::{
        auth::{ServerOrigin, TenantBaseUrl, TokenError, TokenProvider},
        events::{EventConnector, EventSubscription, PluginHostBridge},
        plugin_files::{PluginFileClient, PluginFileError, http::HttpPluginFileClient},
    },
};

/// Errors returned by [`CanopyClient`] operations.
#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    #[error(transparent)]
    Token(#[from] TokenError),
    #[error("API request failed: {0}")]
    Api(#[source] anyhow::Error),
    #[error(transparent)]
    PluginFiles(#[from] PluginFileError),
    #[error("invalid plugin frontend source: {0}")]
    InvalidFrontend(#[source] anyhow::Error),
}

impl From<canopy_api_client::Error<api_types::ErrorResponse>> for ClientError {
    fn from(err: canopy_api_client::Error<api_types::ErrorResponse>) -> Self {
        match err {
            canopy_api_client::Error::ErrorResponse(response) => Self::Api(anyhow::anyhow!(
                "server returned error ({}): {}",
                response.status().as_u16(),
                response.message
            )),
            other => Self::Api(anyhow::anyhow!("{other}")),
        }
    }
}

struct TokenAuthHeaderProvider(Arc<dyn TokenProvider>);

#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
impl AuthHeaderProvider for TokenAuthHeaderProvider {
    async fn authorization_header(&self) -> Result<Option<String>, String> {
        let token = self.0.access_token().await.map_err(|err| err.to_string())?;

        Ok(Some(token.bearer_header_value()))
    }
}

/// High-level Canopy client SDK entry point.
#[derive(Clone)]
pub struct CanopyClient {
    api: Arc<dyn CanopyApi>,
    files: Arc<dyn PluginFileClient>,
    tokens: Option<Arc<dyn TokenProvider>>,
    bridge: Arc<PluginHostBridge>,
}

impl CanopyClient {
    /// Creates a [`CanopyClient`] from injected outbound ports.
    pub fn new(
        api: Arc<dyn CanopyApi>,
        files: Arc<dyn PluginFileClient>,
        tokens: Option<Arc<dyn TokenProvider>>,
        events: Arc<dyn EventConnector>,
    ) -> Self {
        Self {
            api,
            files,
            tokens,
            bridge: Arc::new(PluginHostBridge::with_connector(events)),
        }
    }

    /// Connects a bearer-authenticated [`CanopyClient`] over HTTP and WebSockets.
    pub fn connect(
        server: ServerOrigin,
        tokens: Arc<dyn TokenProvider>,
    ) -> Result<Self, ClientError> {
        let http = crate::http::build_http_client().map_err(|err| ClientError::Api(err.into()))?;
        let auth = AuthHook::new(Arc::new(TokenAuthHeaderProvider(Arc::clone(&tokens))));

        let api: Arc<dyn CanopyApi> = Arc::new(canopy_api_client::Client::new_with_client(
            server.as_str(),
            http.clone(),
            auth,
        ));

        let files: Arc<dyn PluginFileClient> =
            Arc::new(HttpPluginFileClient::new(http, server.clone()));

        let events: Arc<dyn EventConnector> = Arc::new(
            crate::services::events::websocket::WebSocketEventConnector::new(
                &server,
                Arc::clone(&tokens),
            ),
        );

        Ok(Self::new(api, files, Some(tokens), events))
    }

    /// Connects a path-scoped cookie-authenticated [`CanopyClient`] for a validated [`TenantBaseUrl`].
    pub fn connect_tenant_cookies(tenant: TenantBaseUrl) -> Result<Self, ClientError> {
        let http = crate::http::build_http_client().map_err(|err| ClientError::Api(err.into()))?;

        let api: Arc<dyn CanopyApi> = Arc::new(canopy_api_client::Client::new_with_client(
            tenant.as_str(),
            http.clone(),
            AuthHook::default(),
        ));

        let files: Arc<dyn PluginFileClient> =
            Arc::new(HttpPluginFileClient::new(http, tenant.origin().clone()));

        let events: Arc<dyn EventConnector> = Arc::new(
            crate::services::events::websocket::WebSocketEventConnector::for_tenant_cookies(
                &tenant,
            ),
        );

        Ok(Self::new(api, files, None, events))
    }

    /// Returns the underlying [`CanopyApi`] client.
    pub fn api(&self) -> &dyn CanopyApi {
        self.api.as_ref()
    }

    /// Downloads a static asset belonging to a plugin identity, returning `None` on HTTP 404.
    pub async fn get_plugin_asset(
        &self,
        identity: &PluginIdentity,
        file_path: &PluginFilePath,
    ) -> Result<Option<Vec<u8>>, ClientError> {
        Ok(self.files.get_plugin_asset(identity, file_path).await?)
    }

    /// Downloads a plugin identity's compiled UTF-8 frontend script, returning `None` on HTTP 404.
    pub async fn get_plugin_frontend(
        &self,
        identity: &PluginIdentity,
    ) -> Result<Option<String>, ClientError> {
        let Some(bytes) = self
            .get_plugin_asset(identity, &PluginFilePath::frontend_script())
            .await?
        else {
            return Ok(None);
        };

        let source =
            String::from_utf8(bytes).map_err(|err| ClientError::InvalidFrontend(err.into()))?;

        Ok(Some(source))
    }

    /// Returns the HTTP base URL for a plugin identity's static assets.
    pub fn plugin_asset_base_url(&self, identity: &PluginIdentity) -> String {
        self.files.plugin_asset_base_url(identity)
    }

    /// Invokes a plugin RPC request on `instance_id`.
    pub async fn invoke_rpc(
        &self,
        instance_id: PluginInstanceId,
        request: RpcRequest,
    ) -> Result<RpcResponse, RpcError> {
        let id = Uuid::from(instance_id);
        let wire: api_types::RpcRequest = request.into();

        let response = self
            .api
            .invoke_plugin(&id, &wire)
            .await
            .map_err(|err| RpcError::Other(ClientError::from(err).into()))?;

        RpcResponse::try_from(response)
    }

    /// Subscribes to live host bus events for `instance_id`, lazily starting the reconnect loop.
    pub fn subscribe(&self, instance_id: PluginInstanceId) -> EventSubscription {
        self.bridge.subscribe_handle(instance_id)
    }

    /// Stops event delivery and revokes stored bearer credentials (or ends the cookie session).
    pub async fn logout(&self) -> Result<(), ClientError> {
        self.bridge.stop();

        match &self.tokens {
            Some(tokens) => {
                tokens.revoke().await?;
            }
            None => {
                self.api.logout().await?;
            }
        }

        Ok(())
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use canopy_api_client::{MockCanopyApi, ResponseValue};
    use reqwest::{StatusCode, header::HeaderMap};

    use super::*;
    use crate::services::{
        auth::MockTokenProvider, events::MockEventConnector, plugin_files::MockPluginFileClient,
    };

    #[tokio::test]
    async fn invoke_rpc_maps_non_200_api_errors_to_other() {
        let instance_id = PluginInstanceId::from(Uuid::from_u128(10));
        let mut api = MockCanopyApi::new();

        api.expect_invoke_plugin().returning(|_, _| {
            Err(canopy_api_client::Error::ErrorResponse(ResponseValue::new(
                api_types::ErrorResponse {
                    code: 502,
                    message: "plugin crashed".to_owned(),
                },
                StatusCode::BAD_GATEWAY,
                HeaderMap::new(),
            )))
        });

        let client = CanopyClient::new(
            Arc::new(api),
            Arc::new(MockPluginFileClient::new()),
            None,
            Arc::new(MockEventConnector::new()),
        );

        let err = client
            .invoke_rpc(
                instance_id,
                RpcRequest::new("boom", serde_json::Value::Null),
            )
            .await
            .unwrap_err();

        assert!(matches!(err, RpcError::Other(_)));
    }

    #[tokio::test]
    async fn logout_calls_api_for_cookie_clients_and_revokes_tokens_for_bearer_clients() {
        let mut cookie_api = MockCanopyApi::new();

        cookie_api.expect_logout().once().returning(|| {
            Ok(ResponseValue::new(
                (),
                StatusCode::NO_CONTENT,
                HeaderMap::new(),
            ))
        });

        let cookie_client = CanopyClient::new(
            Arc::new(cookie_api),
            Arc::new(MockPluginFileClient::new()),
            None,
            Arc::new(MockEventConnector::new()),
        );

        cookie_client.logout().await.unwrap();

        let mut tokens = MockTokenProvider::new();
        tokens.expect_revoke().once().returning(|| Ok(()));

        let bearer_client = CanopyClient::new(
            Arc::new(MockCanopyApi::new()),
            Arc::new(MockPluginFileClient::new()),
            Some(Arc::new(tokens)),
            Arc::new(MockEventConnector::new()),
        );

        bearer_client.logout().await.unwrap();
    }

    #[tokio::test]
    async fn get_plugin_frontend_fetches_frontend_script_as_utf8() {
        let identity = PluginIdentity::new(
            "canopy/todo".to_owned().try_into().unwrap(),
            "1.0.0".to_owned().try_into().unwrap(),
        );

        let mut files = MockPluginFileClient::new();

        files
            .expect_get_plugin_asset()
            .once()
            .withf(|_, path| path == &PluginFilePath::frontend_script())
            .returning(|_, _| Ok(Some(b"export default () => null;".to_vec())));

        let client = CanopyClient::new(
            Arc::new(MockCanopyApi::new()),
            Arc::new(files),
            None,
            Arc::new(MockEventConnector::new()),
        );

        let source = client.get_plugin_frontend(&identity).await.unwrap();

        assert_eq!(source.as_deref(), Some("export default () => null;"));
    }
}

use std::{collections::BTreeSet, sync::Arc};

use async_trait::async_trait;
use canopy_api_client::{
    AUTH_ERROR_PREFIX, AuthHeaderProvider, AuthHook, CanopyApi, types as api_types,
};
use canopy_protocol::{PluginFilePath, PluginInstanceId, PluginName, UserId};

use crate::services::{
    auth::{ServerOrigin, TenantBaseUrl, TokenError, TokenProvider},
    events::{EventConnector, EventSubscription, PluginHostBridge},
    live::{LiveConnector, LiveObjectClient},
    plugin_files::{PluginFileClient, PluginFileError, http::HttpPluginFileClient},
    users::{InstanceUserQuery, UserProfileCache, UserService},
};

/// Errors returned by [`CanopyClient`] operations.
#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    #[error(transparent)]
    Token(#[from] TokenError),
    #[error("API request failed: {0}")]
    Unauthorized(#[source] anyhow::Error),
    #[error("API request failed: {0}")]
    Api(#[source] anyhow::Error),
    #[error(transparent)]
    PluginFiles(#[from] PluginFileError),
    #[error("invalid plugin frontend source: {0}")]
    InvalidFrontend(#[source] anyhow::Error),
}

impl ClientError {
    /// Returns `true` when the failure indicates expired, revoked, or missing authentication.
    pub fn is_auth_failure(&self) -> bool {
        matches!(
            self,
            Self::Unauthorized(_)
                | Self::Token(_)
                | Self::PluginFiles(PluginFileError::Unauthorized(_))
        )
    }
}

impl From<canopy_api_client::Error<api_types::ErrorResponse>> for ClientError {
    fn from(err: canopy_api_client::Error<api_types::ErrorResponse>) -> Self {
        match err {
            canopy_api_client::Error::ErrorResponse(response) => {
                let status = response.status();
                let detail = anyhow::anyhow!(
                    "server returned error ({}): {}",
                    status.as_u16(),
                    response.message
                );

                if status == reqwest::StatusCode::UNAUTHORIZED {
                    Self::Unauthorized(detail)
                } else {
                    Self::Api(detail)
                }
            }
            canopy_api_client::Error::Custom(message) => {
                if let Some(detail) = message.strip_prefix(AUTH_ERROR_PREFIX) {
                    Self::Unauthorized(anyhow::anyhow!("{detail}"))
                } else {
                    Self::Api(anyhow::anyhow!("{message}"))
                }
            }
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

    async fn on_unauthorized(&self, rejected_header: Option<&str>) -> bool {
        let Some(raw) = rejected_header.and_then(|header| header.strip_prefix("Bearer ")) else {
            return false;
        };

        let Ok(rejected) = raw.parse() else {
            return false;
        };

        self.0.invalidate(&rejected);

        self.0.access_token().await.is_ok()
    }
}

/// High-level Canopy client SDK entry point.
#[derive(Clone)]
pub struct CanopyClient {
    api: Arc<dyn CanopyApi>,
    files: Arc<dyn PluginFileClient>,
    tokens: Option<Arc<dyn TokenProvider>>,
    bridge: Arc<PluginHostBridge>,
    live: Arc<LiveObjectClient>,
    users: UserService,
}

impl CanopyClient {
    /// Creates a [`CanopyClient`] from injected outbound ports.
    pub fn new(
        api: Arc<dyn CanopyApi>,
        files: Arc<dyn PluginFileClient>,
        tokens: Option<Arc<dyn TokenProvider>>,
        events: Arc<dyn EventConnector>,
        live_connector: Arc<dyn LiveConnector>,
        user_cache: Arc<dyn UserProfileCache>,
    ) -> Self {
        let live = Arc::new(LiveObjectClient::new(live_connector, Arc::clone(&api)));

        Self {
            api,
            files,
            tokens,
            bridge: Arc::new(PluginHostBridge::with_connector(events)),
            live,
            users: UserService::new(user_cache),
        }
    }

    /// Connects a bearer-authenticated [`CanopyClient`] over HTTP and WebSockets.
    pub fn connect(
        server: ServerOrigin,
        tokens: Arc<dyn TokenProvider>,
        build_cache: impl FnOnce(Arc<dyn CanopyApi>) -> Arc<dyn UserProfileCache>,
    ) -> Result<Self, ClientError> {
        let http = crate::http::build_http_client().map_err(|err| ClientError::Api(err.into()))?;
        let auth = AuthHook::new(Arc::new(TokenAuthHeaderProvider(Arc::clone(&tokens))));

        let api: Arc<dyn CanopyApi> = Arc::new(canopy_api_client::Client::new_with_client(
            server.as_str(),
            http.clone(),
            auth,
        ));

        let files: Arc<dyn PluginFileClient> = Arc::new(HttpPluginFileClient::new(
            http,
            server.clone(),
            Arc::clone(&tokens),
        ));

        let events: Arc<dyn EventConnector> = Arc::new(
            crate::services::events::websocket::WebSocketEventConnector::new(
                &server,
                Arc::clone(&tokens),
            ),
        );

        let live: Arc<dyn LiveConnector> = Arc::new(
            crate::services::live::websocket::WebSocketLiveConnector::new(
                &server,
                Arc::clone(&tokens),
            ),
        );

        let user_cache = build_cache(Arc::clone(&api));

        Ok(Self::new(
            api,
            files,
            Some(tokens),
            events,
            live,
            user_cache,
        ))
    }

    /// Connects a path-scoped cookie-authenticated [`CanopyClient`] for a validated [`TenantBaseUrl`].
    pub fn connect_tenant_cookies(
        tenant: TenantBaseUrl,
        build_cache: impl FnOnce(Arc<dyn CanopyApi>) -> Arc<dyn UserProfileCache>,
    ) -> Result<Self, ClientError> {
        let http = crate::http::build_http_client().map_err(|err| ClientError::Api(err.into()))?;

        let api: Arc<dyn CanopyApi> = Arc::new(canopy_api_client::Client::new_with_client(
            tenant.as_str(),
            http.clone(),
            AuthHook::default(),
        ));

        let files: Arc<dyn PluginFileClient> =
            Arc::new(HttpPluginFileClient::for_tenant_cookies(http, &tenant));

        let events: Arc<dyn EventConnector> = Arc::new(
            crate::services::events::websocket::WebSocketEventConnector::for_tenant_cookies(
                &tenant,
            ),
        );

        let live: Arc<dyn LiveConnector> = Arc::new(
            crate::services::live::websocket::WebSocketLiveConnector::for_tenant_cookies(&tenant),
        );

        let user_cache = build_cache(Arc::clone(&api));

        Ok(Self::new(api, files, None, events, live, user_cache))
    }

    /// Returns the underlying [`CanopyApi`] client.
    pub fn api(&self) -> &dyn CanopyApi {
        self.api.as_ref()
    }

    /// Fetches the signed-in user's profile via [`UserService::current_user`].
    pub async fn current_user(&self) -> Result<api_types::UserProfile, ClientError> {
        self.users.current_user().await
    }

    /// Fetches one user profile by ID via [`UserService::get_user`].
    pub async fn get_user(
        &self,
        id: UserId,
    ) -> Result<Option<api_types::UserProfile>, ClientError> {
        self.users.get_user(id).await
    }

    /// Resolves `ids` via [`UserService::get_users`].
    pub async fn get_users(
        &self,
        ids: &BTreeSet<UserId>,
    ) -> Result<Vec<api_types::UserProfile>, ClientError> {
        self.users.get_users(ids).await
    }

    /// Lists or searches users for `instance_id` via the client's [`UserService`].
    pub async fn list_users(
        &self,
        instance_id: PluginInstanceId,
        query: InstanceUserQuery,
    ) -> Result<api_types::InstanceUserPageResponse, ClientError> {
        self.users.list_users(instance_id, query).await
    }

    /// Downloads a static asset belonging to a plugin, returning `None` on HTTP 404.
    pub async fn get_plugin_asset(
        &self,
        name: &PluginName,
        file_path: &PluginFilePath,
    ) -> Result<Option<Vec<u8>>, ClientError> {
        Ok(self.files.get_plugin_asset(name, file_path).await?)
    }

    /// Downloads a plugin's compiled UTF-8 frontend script, returning `None` on HTTP 404.
    pub async fn get_plugin_frontend(
        &self,
        name: &PluginName,
    ) -> Result<Option<String>, ClientError> {
        let Some(bytes) = self
            .get_plugin_asset(name, &PluginFilePath::frontend_script())
            .await?
        else {
            return Ok(None);
        };

        let source =
            String::from_utf8(bytes).map_err(|err| ClientError::InvalidFrontend(err.into()))?;

        Ok(Some(source))
    }

    /// Returns the HTTP base URL for a plugin's static assets.
    pub fn plugin_asset_base_url(&self, name: &PluginName) -> String {
        self.files.plugin_asset_base_url(name)
    }

    /// Returns the current host event bus link state.
    pub fn link_state(&self) -> crate::HostLinkState {
        self.bridge.link_state()
    }

    /// Subscribes to live host bus events for `instance_id`, lazily starting the reconnect loop.
    pub fn subscribe(&self, instance_id: PluginInstanceId) -> EventSubscription {
        self.bridge.subscribe_handle(instance_id)
    }

    /// Returns the shared [`LiveObjectClient`] for opening and mutating LiveObjects.
    pub fn live(&self) -> &Arc<LiveObjectClient> {
        &self.live
    }

    /// Stops event delivery and revokes stored bearer credentials (or ends the cookie session).
    pub async fn logout(&self) -> Result<(), ClientError> {
        self.bridge.stop();
        self.live.stop();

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
        users::MockUserProfileCache,
    };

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
            Arc::new(crate::services::live::MockLiveConnector::new()),
            Arc::new(MockUserProfileCache::new()),
        );

        cookie_client.logout().await.unwrap();

        let mut tokens = MockTokenProvider::new();
        tokens.expect_revoke().once().returning(|| Ok(()));

        let bearer_client = CanopyClient::new(
            Arc::new(MockCanopyApi::new()),
            Arc::new(MockPluginFileClient::new()),
            Some(Arc::new(tokens)),
            Arc::new(MockEventConnector::new()),
            Arc::new(crate::services::live::MockLiveConnector::new()),
            Arc::new(MockUserProfileCache::new()),
        );

        bearer_client.logout().await.unwrap();
    }

    #[tokio::test]
    async fn get_plugin_frontend_fetches_frontend_script_as_utf8() {
        let name: PluginName = "@canopy/plugin-todo".parse().unwrap();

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
            Arc::new(crate::services::live::MockLiveConnector::new()),
            Arc::new(MockUserProfileCache::new()),
        );

        let source = client.get_plugin_frontend(&name).await.unwrap();

        assert_eq!(source.as_deref(), Some("export default () => null;"));

        let mut unauthorized_files = MockPluginFileClient::new();

        unauthorized_files
            .expect_get_plugin_asset()
            .once()
            .returning(|_, _| Err(PluginFileError::Unauthorized(anyhow::anyhow!("expired"))));

        let failing_client = CanopyClient::new(
            Arc::new(MockCanopyApi::new()),
            Arc::new(unauthorized_files),
            None,
            Arc::new(MockEventConnector::new()),
            Arc::new(crate::services::live::MockLiveConnector::new()),
            Arc::new(MockUserProfileCache::new()),
        );

        let err = failing_client.get_plugin_frontend(&name).await.unwrap_err();

        assert!(err.is_auth_failure());
    }

    #[tokio::test]
    async fn token_auth_header_provider_invalidates_and_refreshes_on_unauthorized() {
        let mut tokens = MockTokenProvider::new();
        let tok_1: crate::AccessToken = "tok-1".parse().unwrap();
        let tok_2: crate::AccessToken = "tok-2".parse().unwrap();

        tokens
            .expect_invalidate()
            .once()
            .withf(move |rejected| *rejected == tok_1)
            .returning(|_| ());

        tokens
            .expect_access_token()
            .once()
            .returning(move || Ok(tok_2.clone()));

        let provider = TokenAuthHeaderProvider(Arc::new(tokens));

        assert!(provider.on_unauthorized(Some("Bearer tok-1")).await);
        assert!(!provider.on_unauthorized(None).await);
    }
}

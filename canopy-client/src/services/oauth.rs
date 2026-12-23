use async_trait::async_trait;

#[cfg(feature = "oauth-desktop")]
pub mod desktop;
#[cfg(not(target_arch = "wasm32"))]
mod standard;

#[cfg(not(target_arch = "wasm32"))]
pub use standard::StandardOAuthClient;

use crate::services::{auth::ServerOrigin, credentials::Credentials};

/// Options controlling interactive OAuth authorization.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AuthorizeOptions {
    /// Suppresses automatic browser launch and prints the authorization URL instead.
    pub no_browser: bool,
    /// Requests administrative API scopes in addition to standard scopes.
    pub admin: bool,
    /// Optional tenant slug used to redirect directly to the tenant's SSO provider.
    pub tenant: Option<String>,
}

/// Prepared interactive OAuth authorization URL and callback validation state.
#[derive(Debug, Clone)]
pub struct OAuthAuthorizationRequest {
    pub url: url::Url,
    pub expected_state: String,
    pub expected_issuer: String,
    pub options: AuthorizeOptions,
}

/// Errors returned by OAuth authorization, refresh, and revocation.
#[derive(Debug, thiserror::Error)]
pub enum OAuthError {
    #[error("OAuth request failed: {0}")]
    Protocol(#[from] anyhow::Error),
}

/// Platform-specific browser launcher and redirect callback receiver for interactive OAuth.
#[async_trait]
pub trait OAuthBrowser: Send + Sync + 'static {
    /// Resolves the platform redirect URI, invokes `build_request(redirect_uri)`, launches the
    /// browser, and returns the full redirect callback URL.
    async fn authorize(
        &self,
        build_request: Box<
            dyn FnOnce(String) -> Result<OAuthAuthorizationRequest, OAuthError> + Send,
        >,
    ) -> Result<url::Url, OAuthError>;
}

/// Outbound port for interactive OAuth authorization, token refresh, and token revocation.
#[cfg_attr(any(test, feature = "mock"), mockall::automock)]
#[async_trait]
pub trait OAuthClient: Send + Sync + 'static {
    async fn authorize(
        &self,
        origin: &ServerOrigin,
        options: AuthorizeOptions,
    ) -> Result<Credentials, OAuthError>;

    async fn refresh(
        &self,
        origin: &ServerOrigin,
        refresh_token: &str,
    ) -> Result<Credentials, OAuthError>;

    async fn revoke(
        &self,
        origin: &ServerOrigin,
        credentials: &Credentials,
    ) -> Result<(), OAuthError>;
}

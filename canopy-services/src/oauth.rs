//! OAuth 2.1 Authorization Server and Resource Server services.

use async_trait::async_trait;
use canopy_server_repositories::{
    oauth::{OAuthGrantId, OAuthRepositoryError},
    tenant::{TenantId, TenantRepositoryError},
    users::{UserId, UserRepositoryError},
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub mod authorization;
pub mod client_id_url;
pub mod client_metadata;
pub mod redirect_uri;
pub mod resource;
pub mod resource_uri;
pub mod scope_set;
pub mod tokens;

pub use authorization::OAuthAuthorizationService;
pub use client_id_url::ClientIdUrl;
pub use client_metadata::HttpClientMetadataResolver;
pub use openidconnect::{AccessToken, AuthorizationCode, ClientId, RefreshToken};
pub use redirect_uri::RedirectUri;
pub use resource::OAuthResourceService;
pub use resource_uri::ResourceUri;
pub use scope_set::ScopeSet;

const DEFAULT_PENDING_AUTH_TTL_SECONDS: i64 = 600;
const DEFAULT_AUTH_CODE_TTL_SECONDS: i64 = 60;
const DEFAULT_ACCESS_TOKEN_TTL_SECONDS: u32 = 900;
const DEFAULT_REFRESH_TOKEN_TTL_SECONDS: i64 = 30 * 24 * 60 * 60;

/// Validated OAuth client metadata resolved from a Client ID Metadata Document (CIMD).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientMetadata {
    pub client_id: String,
    pub client_name: String,
    pub redirect_uris: Vec<String>,
    #[serde(default)]
    pub grant_types: Option<Vec<String>>,
    #[serde(default)]
    pub response_types: Option<Vec<String>>,
    #[serde(default)]
    pub token_endpoint_auth_method: Option<String>,
}

impl ClientMetadata {
    /// Validates the metadata document against `expected_client_id` and public CIMD rules.
    pub fn validate(&self, expected_client_id: &str) -> Result<(), OAuthError> {
        // Require exact client_id match, bounded non-empty display name, and at least one redirect URI.
        if self.client_id != expected_client_id
            || self.client_name.trim().is_empty()
            || self.client_name.len() > 200
            || self.redirect_uris.is_empty()
        {
            return Err(OAuthError::InvalidClientMetadata);
        }

        // Only public clients (`token_endpoint_auth_method = "none"`) are supported.
        if let Some(method) = &self.token_endpoint_auth_method
            && method != "none"
        {
            return Err(OAuthError::InvalidClientMetadata);
        }

        // Require `authorization_code` when `grant_types` is declared.
        if let Some(grants) = &self.grant_types
            && !grants.iter().any(|grant| grant == "authorization_code")
        {
            return Err(OAuthError::InvalidClientMetadata);
        }

        // Require `code` when `response_types` is declared.
        if let Some(responses) = &self.response_types
            && !responses.iter().any(|response| response == "code")
        {
            return Err(OAuthError::InvalidClientMetadata);
        }

        Ok(())
    }
}

/// Resolves OAuth client metadata for a URL-shaped `client_id`.
#[cfg_attr(any(test, feature = "mock"), mockall::automock)]
#[async_trait]
pub trait ClientMetadataResolver: Send + Sync {
    async fn resolve(&self, client_id: &str) -> Result<ClientMetadata, OAuthError>;
}

/// Configuration for the OAuth 2.1 authorization server.
#[derive(Clone, Debug)]
pub struct OAuthConfig {
    pub issuer: String,
    pub allowed_resources: Vec<String>,
    pub supported_scopes: Vec<String>,
    pub default_scopes: Vec<String>,
    pub pending_authorization_ttl_seconds: i64,
    pub authorization_code_ttl_seconds: i64,
    pub access_token_ttl_seconds: u32,
    pub refresh_token_ttl_seconds: i64,
}

impl OAuthConfig {
    /// Creates an OAuth configuration rooted at `origin` with the default `/mcp` resource.
    pub fn for_origin(origin: impl Into<String>) -> Self {
        let issuer = origin.into().trim_end_matches('/').to_owned();
        let mcp_resource = format!("{issuer}/mcp");

        Self {
            issuer,
            allowed_resources: vec![mcp_resource],
            supported_scopes: vec!["mcp:access".into()],
            default_scopes: vec!["mcp:access".into()],
            pending_authorization_ttl_seconds: DEFAULT_PENDING_AUTH_TTL_SECONDS,
            authorization_code_ttl_seconds: DEFAULT_AUTH_CODE_TTL_SECONDS,
            access_token_ttl_seconds: DEFAULT_ACCESS_TOKEN_TTL_SECONDS,
            refresh_token_ttl_seconds: DEFAULT_REFRESH_TOKEN_TTL_SECONDS,
        }
    }

    pub fn mcp_resource(&self) -> String {
        format!("{}/mcp", self.issuer)
    }
}

/// Parameters received on the OAuth 2.1 authorization endpoint.
#[derive(Clone, Debug)]
pub struct AuthorizationRequest {
    pub response_type: String,
    pub client_id: String,
    pub redirect_uri: String,
    pub scope: Option<String>,
    pub state: Option<String>,
    pub code_challenge: String,
    pub code_challenge_method: String,
    pub resource: Option<String>,
}

/// Pending authorization transaction created by `start_authorization`.
#[derive(Clone)]
pub struct StartedAuthorization {
    pub transaction_id: Uuid,
    pub browser_binding: String,
    pub expires_at: DateTime<Utc>,
}

impl std::fmt::Debug for StartedAuthorization {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StartedAuthorization")
            .field("transaction_id", &self.transaction_id)
            .field("expires_at", &self.expires_at)
            .finish_non_exhaustive()
    }
}

/// Consent screen details for an authenticated user reviewing a pending OAuth request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConsentDetails {
    pub transaction_id: Uuid,
    pub client_id: String,
    pub client_name: String,
    pub client_host: String,
    pub redirect_host: String,
    pub redirect_is_loopback: bool,
    pub resource: String,
    pub scopes: Vec<String>,
    pub tenant_slug: String,
    pub user_display_name: String,
    pub user_email: String,
}

/// Redirect target produced after approving or denying an OAuth consent request.
#[derive(Clone, PartialEq, Eq)]
pub struct AuthorizationRedirect {
    pub location: String,
}

impl std::fmt::Debug for AuthorizationRedirect {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AuthorizationRedirect")
            .finish_non_exhaustive()
    }
}

/// Parameters for exchanging an authorization code at the token endpoint.
#[derive(Clone)]
pub struct CodeTokenRequest {
    pub code: AuthorizationCode,
    pub redirect_uri: Option<String>,
    pub client_id: ClientId,
    pub code_verifier: String,
    pub resource: Option<String>,
}

/// Parameters for rotating a refresh token at the token endpoint.
#[derive(Clone)]
pub struct RefreshTokenRequest {
    pub refresh_token: RefreshToken,
    pub client_id: ClientId,
    pub scope: Option<String>,
    pub resource: Option<String>,
}

/// Opaque OAuth 2.1 tokens issued by the authorization server.
#[derive(Clone)]
pub struct IssuedTokens {
    pub access_token: AccessToken,
    pub refresh_token: RefreshToken,
    pub expires_in_seconds: u32,
    pub scopes: Vec<String>,
}

impl std::fmt::Debug for IssuedTokens {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IssuedTokens")
            .field("expires_in_seconds", &self.expires_in_seconds)
            .field("scopes", &self.scopes)
            .finish_non_exhaustive()
    }
}

/// Authenticated principal resolved from an OAuth 2.1 Bearer access token.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuthenticatedOAuthPrincipal {
    pub grant_id: OAuthGrantId,
    pub tenant_id: TenantId,
    pub user_id: UserId,
    pub client_id: String,
    pub scopes: Vec<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum OAuthError {
    #[error("invalid OAuth server configuration")]
    InvalidConfiguration,
    #[error("invalid OAuth request: {0}")]
    InvalidRequest(&'static str),
    #[error("authorization request failed and should redirect to client")]
    AuthorizationRedirectError { location: String },
    #[error("invalid client identifier")]
    InvalidClientId,
    #[error("failed to fetch client metadata document")]
    ClientMetadataFetchFailed,
    #[error("invalid client metadata document")]
    InvalidClientMetadata,
    #[error("invalid redirect URI")]
    InvalidRedirectUri,
    #[error("invalid or unsupported scope")]
    InvalidScope,
    #[error("invalid or unsupported target resource")]
    InvalidResource,
    #[error("invalid or expired authorization transaction")]
    InvalidTransaction,
    #[error("signed-in session changed while reviewing consent")]
    SessionChanged,
    #[error("invalid or expired grant")]
    InvalidGrant,
    #[error("invalid or expired access token")]
    InvalidToken,
    #[error("access token lacks required scope")]
    InsufficientScope,
    #[error("user is inactive or tenant is disabled")]
    AccountUnavailable,
    #[error("internal OAuth error: {0}")]
    Internal(#[source] anyhow::Error),
}

impl From<OAuthRepositoryError> for OAuthError {
    fn from(error: OAuthRepositoryError) -> Self {
        Self::Internal(error.into())
    }
}

impl From<UserRepositoryError> for OAuthError {
    fn from(error: UserRepositoryError) -> Self {
        Self::Internal(error.into())
    }
}

impl From<TenantRepositoryError> for OAuthError {
    fn from(error: TenantRepositoryError) -> Self {
        Self::Internal(error.into())
    }
}

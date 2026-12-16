use std::sync::Arc;

use canopy_protocol::{ApiScope, McpScope};
use oauth_as::ProtectedResourceMetadata;

use crate::{
    authn::AuthenticatedPrincipal,
    oauth::{OAuthResourceError, OAuthResourceService},
};

use super::{ApiTokenService, secret::is_api_token};

#[derive(Debug, thiserror::Error)]
pub enum BearerAuthError {
    #[error("invalid or expired bearer token")]
    InvalidToken,
    #[error("bearer token lacks required scope")]
    InsufficientScope,
    #[error("internal bearer authentication error: {0}")]
    Internal(#[source] anyhow::Error),
}

impl From<OAuthResourceError> for BearerAuthError {
    fn from(error: OAuthResourceError) -> Self {
        match error {
            OAuthResourceError::InvalidToken => Self::InvalidToken,
            OAuthResourceError::InsufficientScope => Self::InsufficientScope,
            OAuthResourceError::Internal(error) => Self::Internal(error),
        }
    }
}

/// Unified bearer authenticator dispatching Canopy API tokens and OAuth 2.1 access tokens.
pub struct BearerAuthService {
    oauth: Arc<OAuthResourceService>,
    api_tokens: Arc<ApiTokenService>,
}

impl BearerAuthService {
    pub fn new(oauth: Arc<OAuthResourceService>, api_tokens: Arc<ApiTokenService>) -> Self {
        Self { oauth, api_tokens }
    }

    pub fn issuer(&self) -> &str {
        self.oauth.issuer()
    }

    pub fn api_resource_metadata_url(&self) -> String {
        self.oauth.api_resource_metadata_url()
    }

    pub fn resource_metadata_url(&self) -> String {
        self.oauth.resource_metadata_url()
    }

    pub fn resource_metadata(&self, resource: &str) -> Option<ProtectedResourceMetadata> {
        self.oauth.resource_metadata(resource)
    }

    pub fn well_known_paths(resource: &str) -> (&'static str, String) {
        OAuthResourceService::well_known_paths(resource)
    }

    /// Authenticates a bearer token for the REST API resource with `scope`.
    pub async fn authenticate_api(
        &self,
        token: &str,
        scope: ApiScope,
    ) -> Result<AuthenticatedPrincipal, BearerAuthError> {
        if is_api_token(token) {
            return self.api_tokens.authenticate(token, scope.into()).await;
        }

        Ok(self.oauth.authenticate_api(token, scope).await?)
    }

    /// Authenticates a bearer token for the MCP resource.
    pub async fn authenticate_mcp(
        &self,
        token: &str,
    ) -> Result<AuthenticatedPrincipal, BearerAuthError> {
        if is_api_token(token) {
            return self
                .api_tokens
                .authenticate(token, McpScope::Access.into())
                .await;
        }

        Ok(self.oauth.authenticate_mcp(token).await?)
    }
}

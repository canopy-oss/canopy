use std::{collections::BTreeSet, sync::Arc};

use canopy_protocol::{ApiScope, McpScope, Scope};
use canopy_server_repositories::users::UserRepository;
use chrono::Utc;
use oauth_as::ProtectedResourceMetadata;

use crate::{
    authn::{
        AccountVerifier, AuthenticatedPrincipal, AuthenticationContext,
        oauth::{OAuthResourceError, OAuthResourceService},
    },
    token::TokenFactory,
};

#[cfg(test)]
mod tests;

/// Recognizable prefix for Canopy API tokens.
pub const API_TOKEN_PREFIX: &str = "cnp_";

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
    users: Arc<dyn UserRepository>,
    accounts: AccountVerifier,
    tokens: Arc<dyn TokenFactory>,
}

impl BearerAuthService {
    pub fn new(
        oauth: Arc<OAuthResourceService>,
        users: Arc<dyn UserRepository>,
        accounts: AccountVerifier,
        tokens: Arc<dyn TokenFactory>,
    ) -> Self {
        Self {
            oauth,
            users,
            accounts,
            tokens,
        }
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
    #[tracing::instrument(skip_all, level = "debug", fields(scope = scope.as_str()))]
    pub async fn authenticate_api(
        &self,
        token: &str,
        scope: ApiScope,
    ) -> Result<AuthenticatedPrincipal, BearerAuthError> {
        if self.tokens.matches(API_TOKEN_PREFIX, token) {
            return self.authenticate_api_token(token, scope.into()).await;
        }

        Ok(self.oauth.authenticate_api(token, scope).await?)
    }

    /// Authenticates a bearer token for the MCP resource.
    #[tracing::instrument(skip_all, level = "debug")]
    pub async fn authenticate_mcp(
        &self,
        token: &str,
    ) -> Result<AuthenticatedPrincipal, BearerAuthError> {
        if self.tokens.matches(API_TOKEN_PREFIX, token) {
            return self
                .authenticate_api_token(token, McpScope::Access.into())
                .await;
        }

        Ok(self.oauth.authenticate_mcp(token).await?)
    }

    /// Authenticates a raw Canopy API token and verifies `required_scope`.
    #[tracing::instrument(skip_all, level = "debug", fields(scope = required_scope.as_str()))]
    pub async fn authenticate_api_token(
        &self,
        raw_token: &str,
        required_scope: Scope,
    ) -> Result<AuthenticatedPrincipal, BearerAuthError> {
        if !self.tokens.matches(API_TOKEN_PREFIX, raw_token) {
            return Err(BearerAuthError::InvalidToken);
        }

        let hash = self.tokens.hash(raw_token);

        let token = self
            .users
            .find_api_token_by_hash(&hash)
            .await
            .map_err(|error| BearerAuthError::Internal(error.into()))?
            .ok_or(BearerAuthError::InvalidToken)?;

        let now = Utc::now();

        if token.revoked_at.is_some() || token.expires_at.is_some_and(|expires| expires <= now) {
            return Err(BearerAuthError::InvalidToken);
        }

        self.accounts
            .verify(token.tenant_id, token.user_id)
            .await
            .map_err(|error| BearerAuthError::Internal(error.into()))?
            .ok_or(BearerAuthError::InvalidToken)?;

        let scopes: BTreeSet<Scope> = token.scopes.into_iter().collect();

        if !scopes.contains(&required_scope) {
            return Err(BearerAuthError::InsufficientScope);
        }

        if let Err(error) = self
            .users
            .touch_api_token_last_used(token.tenant_id, token.id, now)
            .await
        {
            tracing::warn!(%error, token_id = %token.id, "failed to update API token last_used_at");
        }

        Ok(AuthenticatedPrincipal {
            tenant_id: token.tenant_id,
            user_id: token.user_id,
            authentication: AuthenticationContext::ApiToken {
                token_id: token.id,
                scopes,
                acp_session_id: token.acp_session_id,
            },
        })
    }
}

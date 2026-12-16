//! Personal access tokens, service account API tokens, and unified bearer authentication.

use std::{collections::BTreeSet, sync::Arc};

use canopy_protocol::{ApiTokenId, Scope};
use canopy_server_repositories::{
    api_token::{ApiToken, ApiTokenRepository, ApiTokenRepositoryError},
    tenant::TenantId,
    users::{User, UserId, UserKind, UserRole, UserStatus},
};
use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::authn::{
    AccountVerifier, AccountVerifierError, AuthenticatedPrincipal, AuthenticationContext,
};

mod bearer;
mod name;
mod secret;
#[cfg(test)]
mod tests;

pub use bearer::{BearerAuthError, BearerAuthService};
pub use name::{ApiTokenName, InvalidApiTokenName};
pub use secret::{API_TOKEN_PREFIX, hash as api_token_hash, is_api_token};

/// Input parameters for minting an API token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateApiToken {
    pub name: ApiTokenName,
    pub scopes: BTreeSet<Scope>,
    pub expires_at: Option<DateTime<Utc>>,
}

/// Non-secret metadata describing an issued API token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiTokenSummary {
    pub id: ApiTokenId,
    pub name: String,
    pub token_prefix: String,
    pub scopes: Vec<Scope>,
    pub expires_at: Option<DateTime<Utc>>,
    pub revoked_at: Option<DateTime<Utc>>,
    pub last_used_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub created_by: Option<UserId>,
}

/// Newly created API token including its one-time plaintext secret.
#[derive(Clone, PartialEq, Eq)]
pub struct IssuedApiToken {
    pub summary: ApiTokenSummary,
    pub token: String,
}

impl std::fmt::Debug for IssuedApiToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IssuedApiToken")
            .field("summary", &self.summary)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ApiTokenServiceError {
    #[error("session authentication is required")]
    SessionRequired,
    #[error("account is unavailable")]
    AccountUnavailable,
    #[error("at least one valid scope is required")]
    EmptyScopes,
    #[error("requested scopes exceed account role")]
    ForbiddenScope,
    #[error("token expiration must be in the future")]
    InvalidExpiration,
    #[error("api token was not found")]
    NotFound,
    #[error("internal api token error: {0}")]
    Internal(#[source] anyhow::Error),
}

impl From<ApiTokenRepositoryError> for ApiTokenServiceError {
    fn from(error: ApiTokenRepositoryError) -> Self {
        match error {
            ApiTokenRepositoryError::Storage(error) => Self::Internal(error),
        }
    }
}

impl From<AccountVerifierError> for ApiTokenServiceError {
    fn from(error: AccountVerifierError) -> Self {
        Self::Internal(error.into())
    }
}

impl From<ApiToken> for ApiTokenSummary {
    fn from(value: ApiToken) -> Self {
        Self {
            id: value.id,
            name: value.name,
            token_prefix: value.token_prefix,
            scopes: value.scopes,
            expires_at: value.expires_at,
            revoked_at: value.revoked_at,
            last_used_at: value.last_used_at,
            created_at: value.created_at,
            created_by: value.created_by,
        }
    }
}

pub struct ApiTokenService {
    repository: Arc<dyn ApiTokenRepository>,
    accounts: AccountVerifier,
}

impl ApiTokenService {
    pub fn new(repository: Arc<dyn ApiTokenRepository>, accounts: AccountVerifier) -> Self {
        Self {
            repository,
            accounts,
        }
    }

    async fn verify_human_session(
        &self,
        principal: &AuthenticatedPrincipal,
    ) -> Result<User, ApiTokenServiceError> {
        Self::require_session(principal)?;

        let account = self
            .accounts
            .verify(principal.tenant_id, principal.user_id)
            .await?
            .ok_or(ApiTokenServiceError::AccountUnavailable)?;

        if account.user.kind != UserKind::Human {
            return Err(ApiTokenServiceError::AccountUnavailable);
        }

        Ok(account.user)
    }

    /// Creates a personal access token for an interactive human session.
    pub async fn create_personal_token(
        &self,
        principal: &AuthenticatedPrincipal,
        request: CreateApiToken,
    ) -> Result<IssuedApiToken, ApiTokenServiceError> {
        let user = self.verify_human_session(principal).await?;

        self.issue_for_user(principal.tenant_id, &user, Some(principal.user_id), request)
            .await
    }

    /// Lists personal access tokens owned by the interactive human session user.
    pub async fn list_personal_tokens(
        &self,
        principal: &AuthenticatedPrincipal,
    ) -> Result<Vec<ApiTokenSummary>, ApiTokenServiceError> {
        self.verify_human_session(principal).await?;

        self.list_for_user(principal.tenant_id, principal.user_id)
            .await
    }

    /// Revokes one personal access token owned by the interactive human session user.
    pub async fn revoke_personal_token(
        &self,
        principal: &AuthenticatedPrincipal,
        token_id: ApiTokenId,
    ) -> Result<(), ApiTokenServiceError> {
        self.verify_human_session(principal).await?;

        self.revoke_for_user(principal.tenant_id, principal.user_id, token_id)
            .await
    }

    /// Issues an API token bound to `target_user`, validating status and scopes against `target_user.role`.
    pub(crate) async fn issue_for_user(
        &self,
        tenant_id: TenantId,
        target_user: &User,
        created_by: Option<UserId>,
        request: CreateApiToken,
    ) -> Result<IssuedApiToken, ApiTokenServiceError> {
        if target_user.status != UserStatus::Active {
            return Err(ApiTokenServiceError::AccountUnavailable);
        }

        if request.scopes.is_empty() {
            return Err(ApiTokenServiceError::EmptyScopes);
        }

        let requires_manager = request
            .scopes
            .iter()
            .copied()
            .any(Scope::requires_management_role);

        if requires_manager && !matches!(target_user.role, UserRole::Admin | UserRole::Owner) {
            return Err(ApiTokenServiceError::ForbiddenScope);
        }

        let now = Utc::now();

        if let Some(expires_at) = request.expires_at
            && expires_at <= now
        {
            return Err(ApiTokenServiceError::InvalidExpiration);
        }

        let generated = secret::generate();

        let record = ApiToken {
            id: Uuid::new_v4().into(),
            tenant_id,
            user_id: target_user.id,
            name: request.name.into(),
            token_prefix: generated.prefix,
            token_hash: generated.hash,
            scopes: request.scopes.into_iter().collect(),
            expires_at: request.expires_at,
            revoked_at: None,
            last_used_at: None,
            created_at: now,
            created_by,
        };

        let created = self.repository.create(record).await?;

        Ok(IssuedApiToken {
            summary: created.into(),
            token: generated.plaintext,
        })
    }

    pub(crate) async fn list_for_user(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
    ) -> Result<Vec<ApiTokenSummary>, ApiTokenServiceError> {
        let records = self.repository.list_for_user(tenant_id, user_id).await?;

        Ok(records.into_iter().map(Into::into).collect())
    }

    pub(crate) async fn revoke_for_user(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
        token_id: ApiTokenId,
    ) -> Result<(), ApiTokenServiceError> {
        let revoked = self
            .repository
            .revoke(tenant_id, user_id, token_id, Utc::now())
            .await?;

        if !revoked {
            return Err(ApiTokenServiceError::NotFound);
        }

        Ok(())
    }

    /// Authenticates a raw Canopy API token and verifies `required_scope`.
    pub async fn authenticate(
        &self,
        raw_token: &str,
        required_scope: Scope,
    ) -> Result<AuthenticatedPrincipal, BearerAuthError> {
        if !secret::is_api_token(raw_token) {
            return Err(BearerAuthError::InvalidToken);
        }

        let hash = secret::hash(raw_token);

        let token = self
            .repository
            .find_by_hash(&hash)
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
            .repository
            .touch_last_used(token.tenant_id, token.id, now)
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
            },
        })
    }

    fn require_session(principal: &AuthenticatedPrincipal) -> Result<(), ApiTokenServiceError> {
        match principal.authentication {
            AuthenticationContext::Session { .. } => Ok(()),
            _ => Err(ApiTokenServiceError::SessionRequired),
        }
    }
}

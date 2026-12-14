use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{tenant::TenantId, users::UserId};

/// Identifier for an OAuth authorization grant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct OAuthGrantId(Uuid);

impl OAuthGrantId {
    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }
}

impl Default for OAuthGrantId {
    fn default() -> Self {
        Self::new()
    }
}

impl From<Uuid> for OAuthGrantId {
    fn from(value: Uuid) -> Self {
        Self(value)
    }
}

impl From<OAuthGrantId> for Uuid {
    fn from(value: OAuthGrantId) -> Self {
        value.0
    }
}

impl std::str::FromStr for OAuthGrantId {
    type Err = uuid::Error;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        value.parse::<Uuid>().map(Into::into)
    }
}

impl std::fmt::Display for OAuthGrantId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&self.0, f)
    }
}

/// Pending OAuth authorization request awaiting user consent.
#[derive(Clone, PartialEq, Eq)]
pub struct PendingOAuthAuthorization {
    pub id: Uuid,
    pub client_id: String,
    pub client_name: String,
    pub redirect_uri: String,
    pub state: Option<String>,
    pub code_challenge: String,
    pub resource: String,
    pub scopes: Vec<String>,
    pub browser_binding_hash: String,
    pub reviewed_tenant_id: Option<TenantId>,
    pub reviewed_user_id: Option<UserId>,
    pub reviewed_session_id: Option<Uuid>,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
}

impl std::fmt::Debug for PendingOAuthAuthorization {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PendingOAuthAuthorization")
            .field("id", &self.id)
            .field("client_id", &self.client_id)
            .field("client_name", &self.client_name)
            .field("resource", &self.resource)
            .field("scopes", &self.scopes)
            .field("reviewed_tenant_id", &self.reviewed_tenant_id)
            .field("reviewed_user_id", &self.reviewed_user_id)
            .field("expires_at", &self.expires_at)
            .finish_non_exhaustive()
    }
}

/// OAuth authorization code bound to a user, client, and PKCE challenge.
#[derive(Clone, PartialEq, Eq)]
pub struct OAuthAuthorizationCode {
    pub code_hash: String,
    pub tenant_id: TenantId,
    pub user_id: UserId,
    pub client_id: String,
    pub client_name: String,
    pub redirect_uri: String,
    pub code_challenge: String,
    pub resource: String,
    pub scopes: Vec<String>,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub redeemed_at: Option<DateTime<Utc>>,
    pub grant_id: Option<OAuthGrantId>,
}

impl std::fmt::Debug for OAuthAuthorizationCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OAuthAuthorizationCode")
            .field("tenant_id", &self.tenant_id)
            .field("user_id", &self.user_id)
            .field("client_id", &self.client_id)
            .field("resource", &self.resource)
            .field("scopes", &self.scopes)
            .field("expires_at", &self.expires_at)
            .field("redeemed_at", &self.redeemed_at)
            .field("grant_id", &self.grant_id)
            .finish_non_exhaustive()
    }
}

/// Persisted OAuth grant representing an approved client connection for one tenant user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OAuthGrant {
    pub id: OAuthGrantId,
    pub tenant_id: TenantId,
    pub user_id: UserId,
    pub client_id: String,
    pub client_name: String,
    pub resource: String,
    pub scopes: Vec<String>,
    pub created_at: DateTime<Utc>,
    pub last_used_at: Option<DateTime<Utc>>,
    pub revoked_at: Option<DateTime<Utc>>,
}

/// Hashed opaque access token belonging to an OAuth grant.
#[derive(Clone, PartialEq, Eq)]
pub struct OAuthAccessToken {
    pub id: Uuid,
    pub grant_id: OAuthGrantId,
    pub token_hash: String,
    pub scopes: Vec<String>,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
}

impl std::fmt::Debug for OAuthAccessToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OAuthAccessToken")
            .field("id", &self.id)
            .field("grant_id", &self.grant_id)
            .field("scopes", &self.scopes)
            .field("expires_at", &self.expires_at)
            .finish_non_exhaustive()
    }
}

/// Hashed refresh token belonging to an OAuth grant.
#[derive(Clone, PartialEq, Eq)]
pub struct OAuthRefreshToken {
    pub id: Uuid,
    pub grant_id: OAuthGrantId,
    pub token_hash: String,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub used_at: Option<DateTime<Utc>>,
}

impl std::fmt::Debug for OAuthRefreshToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OAuthRefreshToken")
            .field("id", &self.id)
            .field("grant_id", &self.grant_id)
            .field("expires_at", &self.expires_at)
            .field("used_at", &self.used_at)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum OAuthRepositoryError {
    #[error("database engine error: {0}")]
    EngineError(#[source] anyhow::Error),
}

/// Persistence primitives only. OAuth protocol validation, replay, and revocation policy live in services.
#[cfg_attr(feature = "mock", mockall::automock)]
#[async_trait]
pub trait OAuthRepository: Send + Sync {
    async fn create_pending_authorization(
        &self,
        pending: PendingOAuthAuthorization,
    ) -> Result<PendingOAuthAuthorization, OAuthRepositoryError>;

    async fn get_pending_authorization(
        &self,
        id: Uuid,
    ) -> Result<Option<PendingOAuthAuthorization>, OAuthRepositoryError>;

    async fn bind_pending_authorization_account(
        &self,
        id: Uuid,
        tenant_id: TenantId,
        user_id: UserId,
        session_id: Uuid,
    ) -> Result<bool, OAuthRepositoryError>;

    async fn delete_pending_authorization(
        &self,
        id: Uuid,
    ) -> Result<Option<PendingOAuthAuthorization>, OAuthRepositoryError>;

    async fn delete_expired_pending_authorizations(
        &self,
        before: DateTime<Utc>,
    ) -> Result<u64, OAuthRepositoryError>;

    async fn create_authorization_code(
        &self,
        code: OAuthAuthorizationCode,
    ) -> Result<OAuthAuthorizationCode, OAuthRepositoryError>;

    async fn find_authorization_code(
        &self,
        code_hash: &str,
    ) -> Result<Option<OAuthAuthorizationCode>, OAuthRepositoryError>;

    async fn delete_expired_unredeemed_codes(
        &self,
        before: DateTime<Utc>,
    ) -> Result<u64, OAuthRepositoryError>;

    async fn find_access_token_by_hash(
        &self,
        token_hash: &str,
    ) -> Result<Option<(OAuthAccessToken, OAuthGrant)>, OAuthRepositoryError>;

    async fn find_refresh_token_by_hash(
        &self,
        token_hash: &str,
    ) -> Result<Option<(OAuthRefreshToken, OAuthGrant)>, OAuthRepositoryError>;

    async fn touch_grant_last_used_if_stale(
        &self,
        grant_id: OAuthGrantId,
        now: DateTime<Utc>,
        stale_before: DateTime<Utc>,
    ) -> Result<(), OAuthRepositoryError>;

    async fn list_active_grants(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
    ) -> Result<Vec<OAuthGrant>, OAuthRepositoryError>;

    async fn revoke_user_grant(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
        grant_id: OAuthGrantId,
        revoked_at: DateTime<Utc>,
    ) -> Result<bool, OAuthRepositoryError>;

    async fn begin_transaction(
        &self,
    ) -> Result<Box<dyn OAuthRepositoryTransaction>, OAuthRepositoryError>;
}

/// Exclusive database transaction over OAuth persistence primitives.
#[cfg_attr(feature = "mock", mockall::automock)]
#[async_trait]
pub trait OAuthRepositoryTransaction: Send {
    async fn find_authorization_code(
        &mut self,
        code_hash: &str,
    ) -> Result<Option<OAuthAuthorizationCode>, OAuthRepositoryError>;

    /// Marks `code_hash` as redeemed only if `redeemed_at` is null. Returns `true` if updated.
    async fn mark_authorization_code_redeemed(
        &mut self,
        code_hash: &str,
        redeemed_at: DateTime<Utc>,
        grant_id: OAuthGrantId,
    ) -> Result<bool, OAuthRepositoryError>;

    async fn create_grant(&mut self, grant: OAuthGrant)
    -> Result<OAuthGrant, OAuthRepositoryError>;

    async fn create_access_token(
        &mut self,
        token: OAuthAccessToken,
    ) -> Result<OAuthAccessToken, OAuthRepositoryError>;

    async fn create_refresh_token(
        &mut self,
        token: OAuthRefreshToken,
    ) -> Result<OAuthRefreshToken, OAuthRepositoryError>;

    async fn find_access_token_by_hash(
        &mut self,
        token_hash: &str,
    ) -> Result<Option<(OAuthAccessToken, OAuthGrant)>, OAuthRepositoryError>;

    async fn find_refresh_token_by_hash(
        &mut self,
        token_hash: &str,
    ) -> Result<Option<(OAuthRefreshToken, OAuthGrant)>, OAuthRepositoryError>;

    /// Marks `token_id` as used only if `used_at` is null. Returns `true` if updated.
    async fn mark_refresh_token_used(
        &mut self,
        token_id: Uuid,
        used_at: DateTime<Utc>,
    ) -> Result<bool, OAuthRepositoryError>;

    /// Sets `revoked_at` on `grant_id` only if it is null. Returns `true` if updated.
    async fn revoke_grant(
        &mut self,
        grant_id: OAuthGrantId,
        revoked_at: DateTime<Utc>,
    ) -> Result<bool, OAuthRepositoryError>;

    async fn touch_grant_last_used(
        &mut self,
        grant_id: OAuthGrantId,
        used_at: DateTime<Utc>,
    ) -> Result<(), OAuthRepositoryError>;

    async fn commit(self: Box<Self>) -> Result<(), OAuthRepositoryError>;

    async fn rollback(self: Box<Self>) -> Result<(), OAuthRepositoryError>;
}

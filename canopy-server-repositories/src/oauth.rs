use async_trait::async_trait;
use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::{tenant::TenantId, users::UserId};

/// Pending OAuth authorization request awaiting user consent.
#[derive(Clone, PartialEq, Eq)]
pub struct PendingOAuthAuthorization {
    pub id: Uuid,
    pub client_id: String,
    pub client_name: String,
    pub redirect_uri: String,
    pub redirect_uri_was_explicit: bool,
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

#[derive(Debug, thiserror::Error)]
pub enum OAuthRepositoryError {
    #[error("database engine error: {0}")]
    EngineError(#[source] anyhow::Error),
}

/// Persistence primitives for pending browser-bound OAuth consent transactions.
#[cfg_attr(feature = "mock", mockall::automock)]
#[async_trait]
pub trait PendingOAuthAuthorizationRepository: Send + Sync {
    async fn record_grant_origin(
        &self,
        consent_id: &str,
        session_id: Uuid,
    ) -> Result<(), OAuthRepositoryError>;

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
}

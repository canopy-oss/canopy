use async_trait::async_trait;
use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::{tenant::TenantId, users::UserId};

#[derive(Clone)]
pub struct Session {
    pub id: Uuid,
    pub tenant_id: TenantId,
    pub user_id: UserId,
    pub token_hash: Vec<u8>,
    pub identity_provider_issuer: String,
    pub authenticated_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub revoked_at: Option<DateTime<Utc>>,
}

impl std::fmt::Debug for Session {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Session")
            .field("id", &self.id)
            .field("tenant_id", &self.tenant_id)
            .field("user_id", &self.user_id)
            .field("identity_provider_issuer", &self.identity_provider_issuer)
            .field("authenticated_at", &self.authenticated_at)
            .field("created_at", &self.created_at)
            .field("expires_at", &self.expires_at)
            .field("revoked_at", &self.revoked_at)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum SessionRepositoryError {
    #[error("session storage failed")]
    Storage(#[source] anyhow::Error),
}

#[cfg_attr(feature = "mock", mockall::automock)]
#[async_trait]
pub trait SessionRepository: Send + Sync {
    async fn create(&self, session: Session) -> Result<(), SessionRepositoryError>;

    async fn find(&self, token_hash: &[u8]) -> Result<Option<Session>, SessionRepositoryError>;

    async fn extend(
        &self,
        id: Uuid,
        expires_at: DateTime<Utc>,
    ) -> Result<(), SessionRepositoryError>;

    async fn revoke(&self, id: Uuid, at: DateTime<Utc>) -> Result<(), SessionRepositoryError>;

    async fn revoke_user(
        &self,
        tenant: TenantId,
        user: UserId,
        at: DateTime<Utc>,
    ) -> Result<(), SessionRepositoryError>;

    async fn delete_expired(&self, before: DateTime<Utc>) -> Result<(), SessionRepositoryError>;
}

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::{tenant::TenantId, users::UserId};

#[derive(Clone, Debug)]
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

    async fn revoke(&self, id: Uuid, at: DateTime<Utc>) -> Result<(), SessionRepositoryError>;

    async fn revoke_user(
        &self,
        tenant: TenantId,
        user: UserId,
        at: DateTime<Utc>,
    ) -> Result<(), SessionRepositoryError>;

    async fn delete_expired(&self, before: DateTime<Utc>) -> Result<(), SessionRepositoryError>;
}

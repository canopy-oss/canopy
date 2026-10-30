use crate::tenant::TenantId;
use async_trait::async_trait;
use chrono::{DateTime, Utc};

pub struct PendingLogin {
    pub state: String,
    pub nonce: String,
    pub pkce_verifier: String,
    pub browser_binding_hash: String,
    pub expected_issuer: String,
    pub return_path: String,
    pub expires_at: DateTime<Utc>,
}

#[derive(Debug, thiserror::Error)]
pub enum PendingLoginRepositoryError {
    #[error("database engine error: {0}")]
    EngineError(anyhow::Error),
}

#[async_trait]
pub trait PendingLoginRepository {
    async fn create(
        &self,
        tenant_id: TenantId,
        pending_login: PendingLogin,
    ) -> Result<PendingLogin, PendingLoginRepositoryError>;

    async fn consume(
        &self,
        tenant_id: TenantId,
        state: &str,
    ) -> Result<Option<PendingLogin>, PendingLoginRepositoryError>;
}

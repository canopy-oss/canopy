use crate::tenant::TenantId;
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq)]
pub struct PendingLogin {
    pub tenant_id: TenantId,
    pub state: String,
    pub nonce: String,
    pub pkce_verifier: String,
    pub browser_binding_hash: String,
    pub expected_issuer: String,
    /// Hash of the selected configuration; the callback must reject configuration changes.
    pub oidc_config_hash: String,
    pub redirect_uri: String,
    /// The callback must require and validate the verified ID token's auth_time when set.
    pub max_age_seconds: Option<u64>,
    /// Retained so max_age=0 can be checked against transaction start, with bounded clock skew.
    pub created_at: DateTime<Utc>,
    pub return_path: String,
    pub oauth_transaction_id: Option<Uuid>,
    pub expires_at: DateTime<Utc>,
}

#[derive(Debug, thiserror::Error)]
pub enum PendingLoginRepositoryError {
    #[error("database engine error: {0}")]
    EngineError(anyhow::Error),
}

#[cfg_attr(feature = "mock", mockall::automock)]
#[async_trait]
pub trait PendingLoginRepository: Send + Sync {
    async fn create(
        &self,
        tenant_id: TenantId,
        pending_login: PendingLogin,
    ) -> Result<PendingLogin, PendingLoginRepositoryError>;

    /// Atomically remove and return the transaction, at most once. The caller must still
    /// validate expiry, browser binding, and the tenant's current OIDC configuration.
    async fn consume(
        &self,
        tenant_id: TenantId,
        state: &str,
    ) -> Result<Option<PendingLogin>, PendingLoginRepositoryError>;

    async fn delete_expired(
        &self,
        before: DateTime<Utc>,
    ) -> Result<u64, PendingLoginRepositoryError>;
}

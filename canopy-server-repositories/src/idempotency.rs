use async_trait::async_trait;
pub use canopy_protocol::rpc::{PluginStatus, RpcCode};
use canopy_protocol::{PluginInstanceId, TenantId, UserId};
use chrono::{DateTime, Utc};
use serde_json::Value;
use uuid::Uuid;

mod key;

pub use key::{IdempotencyKey, InvalidIdempotencyKey, MAX_IDEMPOTENCY_KEY_LEN};

/// Composite scope isolating an idempotency key to one tenant, user, and plugin instance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdempotencyScope {
    pub tenant_id: TenantId,
    pub user_id: UserId,
    pub plugin_instance_id: PluginInstanceId,
    pub key: IdempotencyKey,
}

/// Cached terminal RPC outcome stored on a completed idempotency record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IdempotencyResponse {
    Ok(Value),
    PluginError(PluginStatus),
}

/// Lifecycle state of a stored RPC idempotency record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IdempotencyStatus {
    Processing {
        lease_token: Uuid,
        locked_until: DateTime<Utc>,
    },
    Completed(IdempotencyResponse),
}

/// Stored RPC idempotency record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdempotencyRecord {
    pub scope: IdempotencyScope,
    pub request_hash: Vec<u8>,
    pub status: IdempotencyStatus,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
}

/// Parameters for claiming a new `processing` idempotency record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaimIdempotencyKey {
    pub scope: IdempotencyScope,
    pub request_hash: Vec<u8>,
    pub lease_token: Uuid,
    pub locked_until: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
}

/// Result of attempting to insert a new `processing` idempotency record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClaimOutcome {
    Acquired,
    Existing(IdempotencyRecord),
}

#[derive(Debug, thiserror::Error)]
pub enum IdempotencyRepositoryError {
    #[error("idempotency transaction conflicted")]
    TransactionConflict,
    #[error("referenced tenant, user, or plugin instance was not found")]
    NotFound,
    #[error("idempotency storage error: {0}")]
    Storage(#[source] anyhow::Error),
}

/// Persistence primitives for RPC idempotency keys and cached responses.
#[cfg_attr(feature = "mock", mockall::automock)]
#[async_trait]
pub trait IdempotencyRepository: Send + Sync {
    /// Atomically inserts a `processing` record or returns the existing record for the same scope.
    async fn claim(
        &self,
        claim: ClaimIdempotencyKey,
    ) -> Result<ClaimOutcome, IdempotencyRepositoryError>;

    /// Atomically replaces the lease on an expired `processing` record, returning whether it succeeded.
    async fn reclaim(
        &self,
        scope: &IdempotencyScope,
        now: DateTime<Utc>,
        lease_token: Uuid,
        locked_until: DateTime<Utc>,
        expires_at: DateTime<Utc>,
    ) -> Result<bool, IdempotencyRepositoryError>;

    /// Transitions a `processing` record matching `lease_token` to `completed` with `response`.
    async fn complete(
        &self,
        scope: &IdempotencyScope,
        lease_token: Uuid,
        response: IdempotencyResponse,
    ) -> Result<bool, IdempotencyRepositoryError>;

    /// Deletes a `processing` record matching `lease_token`, returning whether a row was removed.
    async fn release(
        &self,
        scope: &IdempotencyScope,
        lease_token: Uuid,
    ) -> Result<bool, IdempotencyRepositoryError>;

    /// Deletes records whose `expires_at` is at or before `before`, returning the deleted row count.
    async fn delete_expired(
        &self,
        before: DateTime<Utc>,
    ) -> Result<u64, IdempotencyRepositoryError>;
}

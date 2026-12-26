use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{tenant::TenantId, users::UserId};

/// Unique identifier for a registered user passkey credential.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PasskeyId(Uuid);

impl PasskeyId {
    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }
}

impl Default for PasskeyId {
    fn default() -> Self {
        Self::new()
    }
}

impl From<Uuid> for PasskeyId {
    fn from(value: Uuid) -> Self {
        Self(value)
    }
}

impl From<PasskeyId> for Uuid {
    fn from(value: PasskeyId) -> Self {
        value.0
    }
}

impl std::str::FromStr for PasskeyId {
    type Err = uuid::Error;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        value.parse::<Uuid>().map(Into::into)
    }
}

impl std::fmt::Display for PasskeyId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&self.0, formatter)
    }
}

/// Unique identifier for a one-time passkey setup token.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PasskeySetupTokenId(Uuid);

impl PasskeySetupTokenId {
    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }
}

impl Default for PasskeySetupTokenId {
    fn default() -> Self {
        Self::new()
    }
}

impl From<Uuid> for PasskeySetupTokenId {
    fn from(value: Uuid) -> Self {
        Self(value)
    }
}

impl From<PasskeySetupTokenId> for Uuid {
    fn from(value: PasskeySetupTokenId) -> Self {
        value.0
    }
}

impl std::fmt::Display for PasskeySetupTokenId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&self.0, formatter)
    }
}

/// Registered WebAuthn passkey credential belonging to a user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserPasskey {
    pub id: PasskeyId,
    pub tenant_id: TenantId,
    pub user_id: UserId,
    pub credential_id: Vec<u8>,
    pub passkey_json: serde_json::Value,
    pub created_at: DateTime<Utc>,
    pub last_used_at: Option<DateTime<Utc>>,
}

/// Input payload for registering a new user passkey credential.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewUserPasskey {
    pub tenant_id: TenantId,
    pub user_id: UserId,
    pub credential_id: Vec<u8>,
    pub passkey_json: serde_json::Value,
}

/// One-time setup token permitting passkey registration for a user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PasskeySetupToken {
    pub id: PasskeySetupTokenId,
    pub tenant_id: TenantId,
    pub user_id: UserId,
    pub token_hash: Vec<u8>,
    pub expires_at: DateTime<Utc>,
    pub consumed_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

/// Input payload for creating a one-time passkey setup token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewPasskeySetupToken {
    pub tenant_id: TenantId,
    pub user_id: UserId,
    pub token_hash: Vec<u8>,
    pub expires_at: DateTime<Utc>,
}

/// Errors returned by [`PasskeyRepository`].
#[derive(Debug, thiserror::Error)]
pub enum PasskeyRepositoryError {
    #[error("passkey credential is already registered")]
    DuplicateCredential,
    #[error("passkey or user was not found")]
    NotFound,
    #[error("engine error: {0}")]
    EngineError(#[source] anyhow::Error),
}

/// Interactive transaction for atomic passkey credential and setup-token writes.
#[cfg_attr(feature = "mock", mockall::automock)]
#[async_trait]
pub trait PasskeyRepositoryTransaction: Send {
    async fn create_passkey(
        &mut self,
        passkey: NewUserPasskey,
    ) -> Result<UserPasskey, PasskeyRepositoryError>;

    /// Atomically marks an unexpired, unconsumed setup token as consumed, returning whether it succeeded.
    async fn consume_setup_token(
        &mut self,
        id: PasskeySetupTokenId,
        consumed_at: DateTime<Utc>,
    ) -> Result<bool, PasskeyRepositoryError>;

    async fn commit(self: Box<Self>) -> Result<(), PasskeyRepositoryError>;

    async fn rollback(self: Box<Self>) -> Result<(), PasskeyRepositoryError>;
}

/// Storage port for user passkey credentials and one-time passkey setup tokens.
#[cfg_attr(feature = "mock", mockall::automock)]
#[async_trait]
pub trait PasskeyRepository: Send + Sync {
    async fn create_passkey(
        &self,
        passkey: NewUserPasskey,
    ) -> Result<UserPasskey, PasskeyRepositoryError>;

    async fn list_passkeys_for_tenant(
        &self,
        tenant_id: TenantId,
    ) -> Result<Vec<UserPasskey>, PasskeyRepositoryError>;

    async fn list_passkeys_for_user(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
    ) -> Result<Vec<UserPasskey>, PasskeyRepositoryError>;

    async fn find_passkey_by_credential_id(
        &self,
        tenant_id: TenantId,
        credential_id: &[u8],
    ) -> Result<Option<UserPasskey>, PasskeyRepositoryError>;

    async fn update_passkey(
        &self,
        tenant_id: TenantId,
        id: PasskeyId,
        passkey_json: serde_json::Value,
        last_used_at: DateTime<Utc>,
    ) -> Result<UserPasskey, PasskeyRepositoryError>;

    async fn delete_passkey(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
        id: PasskeyId,
    ) -> Result<bool, PasskeyRepositoryError>;

    async fn create_setup_token(
        &self,
        token: NewPasskeySetupToken,
    ) -> Result<PasskeySetupToken, PasskeyRepositoryError>;

    async fn get_setup_token_by_hash(
        &self,
        token_hash: &[u8],
    ) -> Result<Option<PasskeySetupToken>, PasskeyRepositoryError>;

    /// Atomically marks an unexpired, unconsumed setup token as consumed, returning whether it succeeded.
    async fn consume_setup_token(
        &self,
        id: PasskeySetupTokenId,
        consumed_at: DateTime<Utc>,
    ) -> Result<bool, PasskeyRepositoryError>;

    async fn delete_expired_setup_tokens(
        &self,
        before: DateTime<Utc>,
    ) -> Result<u64, PasskeyRepositoryError>;

    async fn begin_transaction(
        &self,
    ) -> Result<Box<dyn PasskeyRepositoryTransaction>, PasskeyRepositoryError>;
}

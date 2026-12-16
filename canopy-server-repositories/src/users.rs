use crate::tenant::TenantId;
use async_trait::async_trait;
pub use canopy_protocol::{ApiScope, ApiTokenId, McpScope, Scope, UserId};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct UserIdentityId(Uuid);

impl From<Uuid> for UserIdentityId {
    fn from(value: Uuid) -> Self {
        Self(value)
    }
}

impl From<UserIdentityId> for Uuid {
    fn from(value: UserIdentityId) -> Self {
        value.0
    }
}

impl std::str::FromStr for UserIdentityId {
    type Err = uuid::Error;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        value.parse::<Uuid>().map(Into::into)
    }
}

impl std::fmt::Display for UserIdentityId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&self.0, f)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OIDCInfo {
    pub issuer: String,
    pub subject: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    pub display_name: String,
    pub email: String,
    pub email_verified: bool,
    pub avatar_url: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UserKind {
    Human,
    ServiceAccount,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UserStatus {
    Active,
    Inactive,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UserRole {
    Member,
    Admin,
    Owner,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NewUser {
    Human(Profile),
    ServiceAccount {
        display_name: String,
        description: Option<String>,
        role: UserRole,
        created_by: Option<UserId>,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UserPatch {
    pub display_name: Option<String>,
    pub description: Option<Option<String>>,
    pub role: Option<UserRole>,
    pub status: Option<UserStatus>,
}

#[derive(Debug, Clone)]
pub struct User {
    pub id: UserId,
    pub kind: UserKind,
    pub status: UserStatus,
    pub role: UserRole,
    pub revision: u64,
    pub profile: Profile,
    pub description: Option<String>,
    pub created_by: Option<UserId>,
    pub created_at: DateTime<Utc>,
    pub profile_synced_at: DateTime<Utc>,
}

impl User {
    pub fn email(&self) -> Option<&str> {
        match self.kind {
            UserKind::Human => Some(self.profile.email.as_str()),
            UserKind::ServiceAccount => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct UserIdentity {
    pub id: UserIdentityId,
    pub user: UserId,
    pub oidc: OIDCInfo,
    pub created_at: DateTime<Utc>,
}

/// Stored API token record for a human user or service account.
#[derive(Clone)]
pub struct ApiToken {
    pub id: ApiTokenId,
    pub tenant_id: TenantId,
    pub user_id: UserId,
    pub name: String,
    pub token_prefix: String,
    pub token_hash: Vec<u8>,
    pub scopes: Vec<Scope>,
    pub expires_at: Option<DateTime<Utc>>,
    pub revoked_at: Option<DateTime<Utc>>,
    pub last_used_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub created_by: Option<UserId>,
}

impl std::fmt::Debug for ApiToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ApiToken")
            .field("id", &self.id)
            .field("tenant_id", &self.tenant_id)
            .field("user_id", &self.user_id)
            .field("name", &self.name)
            .field("token_prefix", &self.token_prefix)
            .field("scopes", &self.scopes)
            .field("expires_at", &self.expires_at)
            .field("revoked_at", &self.revoked_at)
            .field("last_used_at", &self.last_used_at)
            .field("created_at", &self.created_at)
            .field("created_by", &self.created_by)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum UserRepositoryError {
    #[error("external identity conflicts with an existing association")]
    IdentityConflict,
    #[error("email is already associated with another user")]
    EmailConflict,
    #[error("user does not exist")]
    NotFound,
    #[error("user transaction conflicted")]
    TransactionConflict,
    #[error("database engine error: {0}")]
    EngineError(#[source] anyhow::Error),
}

/// Persistence primitives only. Authentication, linking and provisioning policy live in services.
#[cfg_attr(feature = "mock", mockall::automock)]
#[async_trait]
pub trait UserRepository: Send + Sync {
    /// Create a new active user. Human email addresses are case-insensitively unique across all statuses.
    async fn create(
        &self,
        tenant_id: TenantId,
        user: NewUser,
    ) -> Result<User, UserRepositoryError>;

    /// Fetch the current details about a user.
    async fn get(
        &self,
        tenant_id: TenantId,
        id: UserId,
    ) -> Result<Option<User>, UserRepositoryError>;

    /// List users in `tenant_id`, optionally filtered by `kind`.
    async fn list(
        &self,
        tenant_id: TenantId,
        kind: Option<UserKind>,
    ) -> Result<Vec<User>, UserRepositoryError>;

    /// Find a user based on their current OIDC identity
    async fn find_by_identity(
        &self,
        tenant_id: TenantId,
        identity: &OIDCInfo,
    ) -> Result<Option<User>, UserRepositoryError>;

    /// Case-insensitive lookup across all statuses, including unverified cached emails.
    /// Uses the current snapshot; concurrent changes to the matching set are permitted.
    async fn find_by_email(
        &self,
        tenant_id: TenantId,
        email: &str,
    ) -> Result<Option<User>, UserRepositoryError>;

    /// Create an external identity mapping. This is a strict insert: an existing mapping,
    /// including one with the same owner, returns IdentityConflict. The database enforces
    /// one owner per (issuer, subject), one subject per (user, issuer), and owner existence.
    async fn create_identity(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
        identity: OIDCInfo,
    ) -> Result<UserIdentity, UserRepositoryError>;

    /// Replaces the cached profile data for a User.
    async fn update_profile(
        &self,
        tenant_id: TenantId,
        id: UserId,
        profile: Profile,
    ) -> Result<User, UserRepositoryError>;

    /// Updates mutable fields on a user.
    async fn update(
        &self,
        tenant_id: TenantId,
        id: UserId,
        patch: UserPatch,
    ) -> Result<User, UserRepositoryError>;

    /// Explicit deletion removes the user's identity mappings atomically.
    async fn delete(
        &self,
        tenant_id: TenantId,
        id: UserId,
    ) -> Result<Option<User>, UserRepositoryError>;

    /// Persist a new API token for a user or service account.
    async fn create_api_token(&self, token: ApiToken) -> Result<ApiToken, UserRepositoryError>;

    /// Find an API token by its SHA-256 hash.
    async fn find_api_token_by_hash(
        &self,
        token_hash: &[u8],
    ) -> Result<Option<ApiToken>, UserRepositoryError>;

    /// List API tokens owned by `user_id` within `tenant_id`.
    async fn list_api_tokens(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
    ) -> Result<Vec<ApiToken>, UserRepositoryError>;

    /// Mark an unrevoked API token as revoked, returning whether a row was updated.
    async fn revoke_api_token(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
        id: ApiTokenId,
        at: DateTime<Utc>,
    ) -> Result<bool, UserRepositoryError>;

    /// Record the most recent authentication timestamp for an API token.
    async fn touch_api_token_last_used(
        &self,
        tenant_id: TenantId,
        id: ApiTokenId,
        at: DateTime<Utc>,
    ) -> Result<(), UserRepositoryError>;

    async fn begin_transaction(
        &self,
        tenant_id: TenantId,
    ) -> Result<Box<dyn UserRepositoryTransaction>, UserRepositoryError>;
}

/// Exclusive transaction for a single tenant's users and identities.
#[cfg_attr(feature = "mock", mockall::automock)]
#[async_trait]
pub trait UserRepositoryTransaction: Send {
    /// Create a new active user. Human email addresses are case-insensitively unique across all statuses.
    async fn create(&mut self, user: NewUser) -> Result<User, UserRepositoryError>;

    /// Fetch the current details about a user
    async fn get(&mut self, id: UserId) -> Result<Option<User>, UserRepositoryError>;

    /// Find a user based on their current OIDC identity
    async fn find_by_identity(
        &mut self,
        identity: &OIDCInfo,
    ) -> Result<Option<User>, UserRepositoryError>;

    /// Case-insensitive lookup across all statuses, including unverified cached emails.
    /// Uses the current snapshot; concurrent changes to the matching set are permitted.
    async fn find_by_email(&mut self, email: &str) -> Result<Option<User>, UserRepositoryError>;

    /// Create an external identity mapping. This is a strict insert: an existing mapping,
    /// including one with the same owner, returns IdentityConflict. The database enforces
    /// one owner per (issuer, subject), one subject per (user, issuer), and owner existence.
    async fn create_identity(
        &mut self,
        user_id: UserId,
        identity: OIDCInfo,
    ) -> Result<UserIdentity, UserRepositoryError>;

    /// Replaces the cached profile data for a User.
    async fn update_profile(
        &mut self,
        id: UserId,
        profile: Profile,
    ) -> Result<User, UserRepositoryError>;

    /// Updates mutable fields on a user.
    async fn update(&mut self, id: UserId, patch: UserPatch) -> Result<User, UserRepositoryError>;

    /// Explicit deletion removes the user's identity mappings atomically.
    async fn delete(&mut self, id: UserId) -> Result<Option<User>, UserRepositoryError>;

    /// Commit the transaction
    async fn commit(self: Box<Self>) -> Result<(), UserRepositoryError>;

    /// Roll back the transaction
    async fn rollback(self: Box<Self>) -> Result<(), UserRepositoryError>;
}

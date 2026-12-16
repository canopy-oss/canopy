use crate::tenant::TenantId;
use async_trait::async_trait;
pub use canopy_protocol::UserId;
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
pub struct NewServiceAccount {
    pub display_name: String,
    pub description: Option<String>,
    pub role: UserRole,
    pub created_by: Option<UserId>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ServiceAccountPatch {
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
    /// Create a new active user. Email addresses are case-insensitively unique across all statuses.
    async fn create(
        &self,
        tenant_id: TenantId,
        profile: Profile,
    ) -> Result<User, UserRepositoryError>;

    /// Fetch the current details about a user
    async fn get(
        &self,
        tenant_id: TenantId,
        id: UserId,
    ) -> Result<Option<User>, UserRepositoryError>;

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

    /// Changes administrative status of a user.
    async fn update_status(
        &self,
        tenant_id: TenantId,
        id: UserId,
        status: UserStatus,
    ) -> Result<User, UserRepositoryError>;

    async fn update_role(
        &self,
        tenant_id: TenantId,
        id: UserId,
        role: UserRole,
    ) -> Result<User, UserRepositoryError>;

    /// Create a new active service account.
    async fn create_service_account(
        &self,
        tenant_id: TenantId,
        service_account: NewServiceAccount,
    ) -> Result<User, UserRepositoryError>;

    /// List all service accounts in `tenant_id`.
    async fn list_service_accounts(
        &self,
        tenant_id: TenantId,
    ) -> Result<Vec<User>, UserRepositoryError>;

    /// Update a service account's mutable fields.
    async fn update_service_account(
        &self,
        tenant_id: TenantId,
        id: UserId,
        patch: ServiceAccountPatch,
    ) -> Result<User, UserRepositoryError>;

    /// Delete a service account by identifier, returning `None` if missing or not a service account.
    async fn delete_service_account(
        &self,
        tenant_id: TenantId,
        id: UserId,
    ) -> Result<Option<User>, UserRepositoryError>;

    /// Explicit deletion removes the user's identity mappings atomically.
    async fn delete(
        &self,
        tenant_id: TenantId,
        id: UserId,
    ) -> Result<Option<User>, UserRepositoryError>;

    async fn begin_transaction(
        &self,
        tenant_id: TenantId,
    ) -> Result<Box<dyn UserRepositoryTransaction>, UserRepositoryError>;
}

/// Exclusive transaction for a single tenant's users and identities.
#[cfg_attr(feature = "mock", mockall::automock)]
#[async_trait]
pub trait UserRepositoryTransaction: Send {
    /// Create a new active user. Email addresses are case-insensitively unique across all statuses.
    async fn create(&mut self, profile: Profile) -> Result<User, UserRepositoryError>;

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

    /// Changes administrative status of a user.
    async fn update_status(
        &mut self,
        id: UserId,
        status: UserStatus,
    ) -> Result<User, UserRepositoryError>;

    async fn update_role(
        &mut self,
        id: UserId,
        role: UserRole,
    ) -> Result<User, UserRepositoryError>;

    /// Explicit deletion removes the user's identity mappings atomically.
    async fn delete(&mut self, id: UserId) -> Result<Option<User>, UserRepositoryError>;

    /// Commit the transaction
    async fn commit(self: Box<Self>) -> Result<(), UserRepositoryError>;

    /// Roll back the transaction
    async fn rollback(self: Box<Self>) -> Result<(), UserRepositoryError>;
}

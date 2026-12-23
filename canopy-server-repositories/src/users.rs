use std::num::NonZeroU16;

use crate::tenant::TenantId;
use async_trait::async_trait;
pub use canopy_protocol::{AcpSessionId, ApiScope, ApiTokenId, GroupId, McpScope, Scope, UserId};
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

/// Discriminant for filtering users by account type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UserKind {
    Human,
    ServiceAccount,
    Agent,
}

/// Transport configuration for an agent user.
#[derive(Clone, PartialEq, Eq)]
pub enum AgentTransportConfig {
    AcpHttp {
        endpoint_url: String,
        bearer_token: Option<String>,
        headers: Vec<(String, String)>,
        mcp_token_ttl_seconds: Option<u64>,
    },
    AcpStdio {
        command: String,
        args: Vec<String>,
        env: Vec<(String, String)>,
        mcp_token_ttl_seconds: Option<u64>,
    },
}

impl std::fmt::Debug for AgentTransportConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::AcpHttp {
                endpoint_url,
                bearer_token,
                headers,
                mcp_token_ttl_seconds,
            } => f
                .debug_struct("AcpHttp")
                .field("endpoint_url", endpoint_url)
                .field("has_bearer_token", &bearer_token.is_some())
                .field("header_count", &headers.len())
                .field("mcp_token_ttl_seconds", mcp_token_ttl_seconds)
                .finish(),
            Self::AcpStdio {
                command,
                args,
                env,
                mcp_token_ttl_seconds,
            } => f
                .debug_struct("AcpStdio")
                .field("command", command)
                .field("arg_count", &args.len())
                .field("env_count", &env.len())
                .field("mcp_token_ttl_seconds", mcp_token_ttl_seconds)
                .finish(),
        }
    }
}

/// Profile fields specific to a human user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HumanDetails {
    pub email: String,
    pub email_verified: bool,
    pub avatar_url: Option<String>,
}

/// Metadata specific to a service account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceAccountDetails {
    pub description: Option<String>,
    pub created_by: Option<UserId>,
}

/// Configuration and metadata specific to an agent user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentDetails {
    pub description: Option<String>,
    pub system_prompt: Option<String>,
    pub transport: AgentTransportConfig,
    pub created_by: Option<UserId>,
}

/// Type-specific details for a user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UserDetails {
    Human(HumanDetails),
    ServiceAccount(ServiceAccountDetails),
    Agent(AgentDetails),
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
pub struct NewUser {
    pub display_name: String,
    pub role: UserRole,
    pub details: UserDetails,
}

/// Type-specific mutable fields for updating a user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UserDetailsPatch {
    /// Replaces cached human profile fields and updates `profile_synced_at`.
    Human(HumanDetails),
    ServiceAccount {
        description: Option<Option<String>>,
    },
    Agent {
        description: Option<Option<String>>,
        system_prompt: Option<Option<String>>,
        transport: Option<AgentTransportConfig>,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UserPatch {
    pub display_name: Option<String>,
    pub role: Option<UserRole>,
    pub status: Option<UserStatus>,
    pub details: Option<UserDetailsPatch>,
}

#[derive(Debug, Clone)]
pub struct User {
    pub id: UserId,
    pub display_name: String,
    pub status: UserStatus,
    pub role: UserRole,
    pub revision: u64,
    pub details: UserDetails,
    pub created_at: DateTime<Utc>,
}

impl User {
    /// Returns the account type discriminant of this user.
    pub fn kind(&self) -> UserKind {
        match &self.details {
            UserDetails::Human(_) => UserKind::Human,
            UserDetails::ServiceAccount(_) => UserKind::ServiceAccount,
            UserDetails::Agent(_) => UserKind::Agent,
        }
    }

    /// Returns whether this user is a human account.
    pub fn is_human(&self) -> bool {
        matches!(self.details, UserDetails::Human(_))
    }

    /// Returns the email address for human users, or `None` for non-human accounts.
    pub fn email(&self) -> Option<&str> {
        match &self.details {
            UserDetails::Human(details) => Some(details.email.as_str()),
            UserDetails::ServiceAccount(_) | UserDetails::Agent(_) => None,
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
    pub acp_session_id: Option<AcpSessionId>,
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
            .field("acp_session_id", &self.acp_session_id)
            .finish_non_exhaustive()
    }
}

/// Exclusive position in a user listing ordered by display name and user ID.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserCursor {
    pub display_name: String,
    pub id: UserId,
}

impl From<&User> for UserCursor {
    fn from(user: &User) -> Self {
        Self {
            display_name: user.display_name.clone(),
            id: user.id,
        }
    }
}

/// Optional membership restriction matching users directly or via group membership.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UserMembershipFilter {
    pub users: Vec<UserId>,
    pub groups: Vec<GroupId>,
}

/// Filter and pagination options for querying users within a tenant.
#[derive(Debug, Clone)]
pub struct UserQuery {
    pub ids: Option<Vec<UserId>>,
    pub membership: Option<UserMembershipFilter>,
    pub search: Option<String>,
    pub kinds: Vec<UserKind>,
    pub include_inactive: bool,
    pub after: Option<UserCursor>,
    pub limit: NonZeroU16,
}

/// One page of users and its next pagination cursor.
#[derive(Debug, Clone)]
pub struct UserPage {
    pub users: Vec<User>,
    pub next: Option<UserCursor>,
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
    #[error("invalid user repository request: {0}")]
    InvalidRequest(#[source] anyhow::Error),
    #[error("database engine error: {0}")]
    EngineError(#[source] anyhow::Error),
}

/// Persistence primitives only. Authentication, linking and provisioning policy live in services.
#[cfg_attr(feature = "mock", mockall::automock)]
#[async_trait]
pub trait UserRepository: Send + Sync {
    /// Create a new active user. Human email addresses are case-insensitively unique across all statuses.
    async fn create(&self, tenant_id: TenantId, user: NewUser)
    -> Result<User, UserRepositoryError>;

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

    /// Query users in `tenant_id` using generic ID, membership, search, kind, and cursor filters.
    async fn query(
        &self,
        tenant_id: TenantId,
        query: UserQuery,
    ) -> Result<UserPage, UserRepositoryError>;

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

    /// Updates mutable fields on a user.
    async fn update(&mut self, id: UserId, patch: UserPatch) -> Result<User, UserRepositoryError>;

    /// Explicit deletion removes the user's identity mappings atomically.
    async fn delete(&mut self, id: UserId) -> Result<Option<User>, UserRepositoryError>;

    /// Commit the transaction
    async fn commit(self: Box<Self>) -> Result<(), UserRepositoryError>;

    /// Roll back the transaction
    async fn rollback(self: Box<Self>) -> Result<(), UserRepositoryError>;
}

use async_trait::async_trait;
use chrono::Utc;
use surrealdb::types::{QueryError, SurrealValue, Value};

use crate::{
    surreal_db::{ClientQuery, SurrealClientPool, TransactionQuery},
    tenant::TenantId,
    users::{
        OIDCInfo, Profile, User, UserId, UserIdentity, UserIdentityId, UserRepository,
        UserRepositoryError, UserRepositoryTransaction, UserStatus,
    },
};

mod queries;

impl From<surrealdb::Error> for UserRepositoryError {
    fn from(value: surrealdb::Error) -> Self {
        if matches!(value.query_details(), Some(QueryError::TransactionConflict)) {
            return Self::TransactionConflict;
        }
        // This schema-owned error preserves the missing-owner contract without a preflight read.
        if value.is_thrown() && value.message() == "An error occurred: user_identity_user_not_found"
        {
            return Self::NotFound;
        }
        // 3.2.4 does not expose structured details for unique-index violations.
        // Match only our index names; preserve every other engine error.
        if value
            .message()
            .starts_with("Database index `user_email` already contains ")
        {
            Self::EmailConflict
        } else if [
            "Database index `user_identity_issuer_subject` already contains ",
            "Database index `user_identity_user_issuer` already contains ",
        ]
        .iter()
        .any(|prefix| value.message().starts_with(prefix))
        {
            Self::IdentityConflict
        } else {
            Self::EngineError(value.into())
        }
    }
}

#[derive(Debug, Clone, SurrealValue)]
pub struct SurrealUser {
    pub id: UserId,
    pub status: SurrealUserStatus,
    pub revision: u64,
    pub display_name: String,
    pub email: String,
    pub email_verified: bool,
    pub avatar_url: Option<String>,
    pub created_at: chrono::DateTime<Utc>,
    pub profile_synced_at: chrono::DateTime<Utc>,
}

impl From<SurrealUser> for User {
    fn from(value: SurrealUser) -> Self {
        Self {
            id: value.id,
            status: value.status.into(),
            revision: value.revision,
            profile: Profile {
                display_name: value.display_name,
                email: value.email,
                email_verified: value.email_verified,
                avatar_url: value.avatar_url,
            },
            created_at: value.created_at,
            profile_synced_at: value.profile_synced_at,
        }
    }
}

#[derive(Debug, Clone, Copy, SurrealValue)]
#[surreal(untagged)]
pub enum SurrealUserStatus {
    Active,
    Inactive,
}

impl From<SurrealUserStatus> for UserStatus {
    fn from(status: SurrealUserStatus) -> Self {
        match status {
            SurrealUserStatus::Active => Self::Active,
            SurrealUserStatus::Inactive => Self::Inactive,
        }
    }
}

impl From<UserStatus> for SurrealUserStatus {
    fn from(status: UserStatus) -> Self {
        match status {
            UserStatus::Active => Self::Active,
            UserStatus::Inactive => Self::Inactive,
        }
    }
}

#[derive(Debug, SurrealValue)]
struct SurrealStatusUpdate {
    status: SurrealUserStatus,
}

#[derive(Debug, Clone, SurrealValue)]
struct SurrealProfile {
    display_name: String,
    email: String,
    email_verified: bool,
    avatar_url: Option<String>,
    profile_synced_at: Value,
}

impl From<Profile> for SurrealProfile {
    fn from(profile: Profile) -> Self {
        Self {
            display_name: profile.display_name,
            email: profile.email,
            email_verified: profile.email_verified,
            avatar_url: profile.avatar_url,
            // Reset to NONE so the schema applies its DEFAULT ALWAYS using the database clock.
            profile_synced_at: Value::None,
        }
    }
}

#[derive(Debug, SurrealValue)]
struct SurrealIdentity {
    id: UserIdentityId,
    user: UserId,
    issuer: String,
    subject: String,
    created_at: chrono::DateTime<Utc>,
}

#[derive(Debug, SurrealValue)]
struct NewSurrealIdentity {
    user: UserId,
    issuer: String,
    subject: String,
}

impl From<SurrealIdentity> for UserIdentity {
    fn from(value: SurrealIdentity) -> Self {
        Self {
            id: value.id,
            user: value.user,
            oidc: OIDCInfo {
                issuer: value.issuer,
                subject: value.subject,
            },
            created_at: value.created_at,
        }
    }
}

pub struct SurrealUserRepository {
    db: SurrealClientPool,
}

impl SurrealUserRepository {
    pub fn new(db: SurrealClientPool) -> Self {
        Self { db }
    }

    async fn get_db(&self, tenant_id: TenantId) -> Result<ClientQuery, UserRepositoryError> {
        self.db
            .client(&tenant_id.to_string(), "app")
            .await
            .map_err(Into::into)
    }

    async fn get_transaction(
        &self,
        tenant_id: TenantId,
    ) -> Result<TransactionQuery, UserRepositoryError> {
        self.db
            .transaction(&tenant_id.to_string(), "app")
            .await
            .map_err(Into::into)
    }
}

#[async_trait]
impl UserRepository for SurrealUserRepository {
    async fn create(
        &self,
        tenant_id: TenantId,
        profile: Profile,
    ) -> Result<User, UserRepositoryError> {
        queries::create(&self.get_db(tenant_id).await?, profile).await
    }

    async fn get(
        &self,
        tenant_id: TenantId,
        id: UserId,
    ) -> Result<Option<User>, UserRepositoryError> {
        queries::get(&self.get_db(tenant_id).await?, id).await
    }

    async fn find_by_identity(
        &self,
        tenant_id: TenantId,
        identity: &OIDCInfo,
    ) -> Result<Option<User>, UserRepositoryError> {
        queries::find_by_identity(&self.get_db(tenant_id).await?, identity).await
    }

    async fn find_by_email(
        &self,
        tenant_id: TenantId,
        email: &str,
    ) -> Result<Option<User>, UserRepositoryError> {
        queries::find_by_email(&self.get_db(tenant_id).await?, email).await
    }

    async fn create_identity(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
        identity: OIDCInfo,
    ) -> Result<UserIdentity, UserRepositoryError> {
        queries::create_identity(&self.get_db(tenant_id).await?, user_id, identity).await
    }

    async fn update_profile(
        &self,
        tenant_id: TenantId,
        id: UserId,
        profile: Profile,
    ) -> Result<User, UserRepositoryError> {
        queries::update_profile(&self.get_db(tenant_id).await?, id, profile).await
    }

    async fn update_status(
        &self,
        tenant_id: TenantId,
        id: UserId,
        status: UserStatus,
    ) -> Result<User, UserRepositoryError> {
        queries::update_status(&self.get_db(tenant_id).await?, id, status).await
    }

    async fn delete(
        &self,
        tenant_id: TenantId,
        id: UserId,
    ) -> Result<Option<User>, UserRepositoryError> {
        queries::delete(&self.get_db(tenant_id).await?, id).await
    }

    async fn begin_transaction(
        &self,
        tenant_id: TenantId,
    ) -> Result<Box<dyn UserRepositoryTransaction>, UserRepositoryError> {
        self.get_transaction(tenant_id).await.map(|q| {
            Box::new(SurrealUserTransaction { query: q }) as Box<dyn UserRepositoryTransaction>
        })
    }
}

pub struct SurrealUserTransaction {
    query: TransactionQuery,
}

#[async_trait]
impl UserRepositoryTransaction for SurrealUserTransaction {
    /// Create a new active user. Email addresses are case-insensitively unique across all statuses.
    async fn create(&self, profile: Profile) -> Result<User, UserRepositoryError> {
        queries::create(&self.query, profile).await
    }

    /// Fetch the current details about a user
    async fn get(&self, id: UserId) -> Result<Option<User>, UserRepositoryError> {
        queries::get(&self.query, id).await
    }

    /// Find a user based on their current OIDC identity
    async fn find_by_identity(
        &self,
        identity: &OIDCInfo,
    ) -> Result<Option<User>, UserRepositoryError> {
        queries::find_by_identity(&self.query, identity).await
    }

    /// Case-insensitive lookup across all statuses, including unverified cached emails.
    /// Uses the current snapshot; concurrent changes to the matching set are permitted.
    async fn find_by_email(&self, email: &str) -> Result<Option<User>, UserRepositoryError> {
        queries::find_by_email(&self.query, email).await
    }

    /// Create an external identity mapping. This is a strict insert: an existing mapping,
    /// including one with the same owner, returns IdentityConflict. The database enforces
    /// one owner per (issuer, subject), one subject per (user, issuer), and owner existence.
    async fn create_identity(
        &self,
        user_id: UserId,
        identity: OIDCInfo,
    ) -> Result<UserIdentity, UserRepositoryError> {
        queries::create_identity(&self.query, user_id, identity).await
    }

    /// Replaces the cached profile data for a User.
    async fn update_profile(
        &self,
        id: UserId,
        profile: Profile,
    ) -> Result<User, UserRepositoryError> {
        queries::update_profile(&self.query, id, profile).await
    }

    /// Changes administrative status of a user.
    async fn update_status(
        &self,
        id: UserId,
        status: UserStatus,
    ) -> Result<User, UserRepositoryError> {
        queries::update_status(&self.query, id, status).await
    }

    /// Explicit deletion removes the user's identity mappings atomically.
    async fn delete(&self, id: UserId) -> Result<Option<User>, UserRepositoryError> {
        queries::delete(&self.query, id).await
    }

    async fn commit(self: Box<Self>) -> Result<(), UserRepositoryError> {
        self.query.commit().await?;
        Ok(())
    }

    async fn cancel(self: Box<Self>) -> Result<(), UserRepositoryError> {
        self.query.cancel().await?;
        Ok(())
    }
}

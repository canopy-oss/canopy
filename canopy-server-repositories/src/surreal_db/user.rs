use anyhow::anyhow;
use async_trait::async_trait;
use chrono::Utc;
use surrealdb::types::{QueryError, RecordId, SurrealValue, Value};

use crate::{
    surreal_db::{
        SurrealClientPool,
        query::{ClientQuery, SurrealQuery, TransactionQuery},
    },
    tenant::TenantId,
    users::{
        OIDCInfo, Profile, TransactionalUserRepository, User, UserId, UserIdentity, UserIdentityId,
        UserRepository, UserRepositoryError, UserRepositoryTransaction, UserStatus,
        UserTransaction,
    },
};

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

/// All persistence logic is shared by regular and transaction-backed repositories.
struct UserRepositoryInner<Q> {
    query: Q,
    tenant_id: TenantId,
}

impl<Q: SurrealQuery> UserRepositoryInner<Q> {
    fn check_tenant(&self, tenant_id: TenantId) -> Result<(), UserRepositoryError> {
        if tenant_id != self.tenant_id {
            return Err(UserRepositoryError::EngineError(anyhow!(
                "transaction belongs to tenant {}, not {tenant_id}",
                self.tenant_id
            )));
        }
        Ok(())
    }
}

#[async_trait]
impl<Q: SurrealQuery> UserRepository for UserRepositoryInner<Q> {
    async fn create(
        &self,
        tenant_id: TenantId,
        profile: Profile,
    ) -> Result<User, UserRepositoryError> {
        self.check_tenant(tenant_id)?;
        let stored: Option<SurrealUser> = self
            .query
            .create("user")
            .content(SurrealProfile::from(profile))
            .await?;
        Ok(stored
            .ok_or_else(|| {
                UserRepositoryError::EngineError(anyhow!("expected inserted user, received None"))
            })?
            .into())
    }

    async fn get(
        &self,
        tenant_id: TenantId,
        id: UserId,
    ) -> Result<Option<User>, UserRepositoryError> {
        self.check_tenant(tenant_id)?;
        let stored: Option<SurrealUser> = self.query.select(RecordId::from(id)).await?;
        Ok(stored.map(Into::into))
    }

    async fn find_by_identity(
        &self,
        tenant_id: TenantId,
        identity: &OIDCInfo,
    ) -> Result<Option<User>, UserRepositoryError> {
        self.check_tenant(tenant_id)?;
        let mut response = self
            .query
            .query("SELECT VALUE user.* FROM ONLY user_identity WHERE issuer = $issuer AND subject = $subject LIMIT 1")
            .bind(("issuer", identity.issuer.clone()))
            .bind(("subject", identity.subject.clone()))
            .await?
            .check()?;
        let stored: Option<SurrealUser> = response.take(0)?;
        Ok(stored.map(Into::into))
    }

    async fn find_by_email(
        &self,
        tenant_id: TenantId,
        email: &str,
    ) -> Result<Option<User>, UserRepositoryError> {
        self.check_tenant(tenant_id)?;
        let mut response = self
            .query
            .query("SELECT * FROM user WHERE email_key = string::lowercase($email)")
            .bind(("email", email.to_owned()))
            .await?
            .check()?;
        let stored: Vec<SurrealUser> = response.take(0)?;
        Ok(stored.into_iter().next().map(Into::into))
    }

    async fn create_identity(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
        identity: OIDCInfo,
    ) -> Result<UserIdentity, UserRepositoryError> {
        self.check_tenant(tenant_id)?;

        let stored: Option<SurrealIdentity> = self
            .query
            .create("user_identity")
            .content(NewSurrealIdentity {
                user: user_id,
                issuer: identity.issuer,
                subject: identity.subject,
            })
            .await?;

        Ok(stored
            .ok_or_else(|| UserRepositoryError::EngineError(anyhow!("expected identity mapping")))?
            .into())
    }

    async fn update_profile(
        &self,
        tenant_id: TenantId,
        id: UserId,
        profile: Profile,
    ) -> Result<User, UserRepositoryError> {
        self.check_tenant(tenant_id)?;
        let stored: Option<SurrealUser> = self
            .query
            .update(RecordId::from(id))
            .merge(SurrealProfile::from(profile))
            .await?;
        Ok(stored.ok_or(UserRepositoryError::NotFound)?.into())
    }

    async fn update_status(
        &self,
        tenant_id: TenantId,
        id: UserId,
        status: UserStatus,
    ) -> Result<User, UserRepositoryError> {
        self.check_tenant(tenant_id)?;
        let stored: Option<SurrealUser> = self
            .query
            .update(RecordId::from(id))
            .merge(SurrealStatusUpdate {
                status: status.into(),
            })
            .await?;
        Ok(stored.ok_or(UserRepositoryError::NotFound)?.into())
    }

    async fn delete(
        &self,
        tenant_id: TenantId,
        id: UserId,
    ) -> Result<Option<User>, UserRepositoryError> {
        self.check_tenant(tenant_id)?;
        let stored: Option<SurrealUser> = self.query.delete(RecordId::from(id)).await?;
        Ok(stored.map(Into::into))
    }
}

pub struct SurrealUserRepository {
    db: SurrealClientPool,
}

impl SurrealUserRepository {
    pub fn new(db: SurrealClientPool) -> Self {
        Self { db }
    }

    async fn inner(
        &self,
        tenant_id: TenantId,
    ) -> Result<UserRepositoryInner<ClientQuery>, UserRepositoryError> {
        let client = self.db.client(&tenant_id.to_string(), "app").await?;
        Ok(UserRepositoryInner {
            query: ClientQuery(client.as_ref().clone()),
            tenant_id,
        })
    }
}

#[async_trait]
impl UserRepository for SurrealUserRepository {
    async fn create(
        &self,
        tenant_id: TenantId,
        profile: Profile,
    ) -> Result<User, UserRepositoryError> {
        self.inner(tenant_id)
            .await?
            .create(tenant_id, profile)
            .await
    }
    async fn get(
        &self,
        tenant_id: TenantId,
        id: UserId,
    ) -> Result<Option<User>, UserRepositoryError> {
        self.inner(tenant_id).await?.get(tenant_id, id).await
    }
    async fn find_by_identity(
        &self,
        tenant_id: TenantId,
        identity: &OIDCInfo,
    ) -> Result<Option<User>, UserRepositoryError> {
        self.inner(tenant_id)
            .await?
            .find_by_identity(tenant_id, identity)
            .await
    }
    async fn find_by_email(
        &self,
        tenant_id: TenantId,
        email: &str,
    ) -> Result<Option<User>, UserRepositoryError> {
        self.inner(tenant_id)
            .await?
            .find_by_email(tenant_id, email)
            .await
    }
    async fn create_identity(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
        identity: OIDCInfo,
    ) -> Result<UserIdentity, UserRepositoryError> {
        self.inner(tenant_id)
            .await?
            .create_identity(tenant_id, user_id, identity)
            .await
    }
    async fn update_profile(
        &self,
        tenant_id: TenantId,
        id: UserId,
        profile: Profile,
    ) -> Result<User, UserRepositoryError> {
        self.inner(tenant_id)
            .await?
            .update_profile(tenant_id, id, profile)
            .await
    }
    async fn update_status(
        &self,
        tenant_id: TenantId,
        id: UserId,
        status: UserStatus,
    ) -> Result<User, UserRepositoryError> {
        self.inner(tenant_id)
            .await?
            .update_status(tenant_id, id, status)
            .await
    }

    async fn delete(
        &self,
        tenant_id: TenantId,
        id: UserId,
    ) -> Result<Option<User>, UserRepositoryError> {
        self.inner(tenant_id).await?.delete(tenant_id, id).await
    }
}

#[async_trait]
impl TransactionalUserRepository for SurrealUserRepository {
    async fn begin_transaction(
        &self,
        tenant_id: TenantId,
    ) -> Result<Box<dyn UserRepositoryTransaction>, UserRepositoryError> {
        let client = self.db.client(&tenant_id.to_string(), "app").await?;
        // Surreal::clone creates a dedicated session. Dropping its owned client schedules
        // detach, which cancels this session's open transactions without affecting the pool.
        let tx = client.as_ref().clone().begin().await?;
        Ok(Box::new(UserTransaction {
            repository: UserRepositoryInner {
                query: TransactionQuery(tx),
                tenant_id,
            },
        }))
    }
}

#[async_trait]
impl UserRepositoryTransaction for UserTransaction<UserRepositoryInner<TransactionQuery>> {
    async fn commit(self: Box<Self>) -> Result<(), UserRepositoryError> {
        self.repository.query.0.commit().await?;
        Ok(())
    }

    async fn cancel(self: Box<Self>) -> Result<(), UserRepositoryError> {
        self.repository.query.0.cancel().await?;
        Ok(())
    }
}

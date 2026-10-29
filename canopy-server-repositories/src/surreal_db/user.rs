use anyhow::anyhow;
use async_trait::async_trait;
use chrono::Utc;
use surrealdb::types::{SurrealValue, Uuid};

use crate::{
    surreal_db::SurrealClientPool,
    users::{NewUser, OIDCInfo, Profile, User, UserRepository, UserRepositoryError},
};

impl From<surrealdb::Error> for UserRepositoryError {
    fn from(value: surrealdb::Error) -> Self {
        UserRepositoryError::EngineError(value.into())
    }
}

#[derive(Debug, Clone, SurrealValue)]
pub struct SurrealUser {
    pub id: Uuid,
    pub oidc_issuer: String,
    pub oidc_subject: String,
    pub display_name: String,
    pub email: String,
    pub email_verified: bool,
    pub avatar_url: String,
    pub created_at: chrono::DateTime<Utc>,
    pub profile_synced_at: chrono::DateTime<Utc>,
}

#[derive(Debug, Clone, SurrealValue)]
pub struct SurrealProfile {
    pub display_name: String,
    pub email: String,
    pub email_verified: bool,
    pub avatar_url: String,
}

impl From<SurrealUser> for User {
    fn from(value: SurrealUser) -> Self {
        User {
            id: value.id.into(),
            oidc: OIDCInfo {
                issuer: value.oidc_issuer,
                subject: value.oidc_subject,
            },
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

#[derive(Debug, Clone, SurrealValue)]
pub struct SurrealNewUser {
    pub oidc_issuer: String,
    pub oidc_subject: String,
    pub display_name: String,
    pub email: String,
    pub email_verified: bool,
    pub avatar_url: String,
}

pub struct SurrealUserRepository {
    db: SurrealClientPool,
}

impl SurrealUserRepository {
    pub fn new(db: SurrealClientPool) -> Self {
        Self { db }
    }

    pub async fn create(
        &self,
        tenant_id: uuid::Uuid,
        user: NewUser,
    ) -> Result<User, UserRepositoryError> {
        let new_user = SurrealNewUser {
            oidc_issuer: user.oidc.issuer,
            oidc_subject: user.oidc.subject,
            display_name: user.profile.display_name,
            email: user.profile.email,
            email_verified: user.profile.email_verified,
            avatar_url: user.profile.avatar_url,
        };

        let Some(new_user): Option<SurrealUser> = self
            .db
            .client(&tenant_id.to_string(), "app")
            .await?
            .create("user")
            .content(new_user)
            .await?
        else {
            return Err(UserRepositoryError::EngineError(anyhow!(
                "expected inserted object, received None"
            )));
        };

        Ok(new_user.into())
    }

    async fn get(
        &self,
        tenant_id: uuid::Uuid,
        id: uuid::Uuid,
    ) -> Result<Option<User>, UserRepositoryError> {
        let record: Option<SurrealUser> = self
            .db
            .client(&tenant_id.to_string(), "app")
            .await?
            .select(("user", Uuid::from(id)))
            .await?;

        Ok(record.map(Into::into))
    }

    async fn update_profile(
        &self,
        tenant_id: uuid::Uuid,
        id: uuid::Uuid,
        profile: Profile,
    ) -> Result<User, UserRepositoryError> {
        let profile = SurrealProfile {
            display_name: profile.display_name,
            email: profile.email,
            email_verified: profile.email_verified,
            avatar_url: profile.avatar_url,
        };

        let Some(user): Option<SurrealUser> = self
            .db
            .client(&tenant_id.to_string(), "app")
            .await?
            .update(("user", Uuid::from(id)))
            .merge(profile)
            .await?
        else {
            return Err(UserRepositoryError::EngineError(anyhow!(
                "expected updated object, received None"
            )));
        };

        Ok(user.into())
    }

    async fn delete(
        &self,
        tenant_id: uuid::Uuid,
        id: uuid::Uuid,
    ) -> Result<Option<User>, UserRepositoryError> {
        Ok(self
            .db
            .client(&tenant_id.to_string(), "app")
            .await?
            .delete(("user", Uuid::from(id)))
            .await?
            .map(|deleted: SurrealUser| deleted.into()))
    }
}

#[async_trait]
impl UserRepository for SurrealUserRepository {
    async fn create(
        &self,
        tenant_id: uuid::Uuid,
        user: NewUser,
    ) -> Result<User, UserRepositoryError> {
        self.create(tenant_id, user).await
    }

    async fn get(
        &self,
        tenant_id: uuid::Uuid,
        id: uuid::Uuid,
    ) -> Result<Option<User>, UserRepositoryError> {
        self.get(tenant_id, id).await
    }

    async fn update_profile(
        &self,
        tenant_id: uuid::Uuid,
        id: uuid::Uuid,
        profile: Profile,
    ) -> Result<User, UserRepositoryError> {
        self.update_profile(tenant_id, id, profile).await
    }

    async fn delete(
        &self,
        tenant_id: uuid::Uuid,
        id: uuid::Uuid,
    ) -> Result<Option<User>, UserRepositoryError> {
        self.delete(tenant_id, id).await
    }
}

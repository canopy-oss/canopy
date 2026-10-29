use async_trait::async_trait;
use chrono::{DateTime, Utc};
use uuid::Uuid;

pub struct OIDCInfo {
    pub issuer: String,
    pub subject: String,
}

pub struct Profile {
    pub display_name: String,
    pub email: String,
    pub email_verified: bool,
    pub avatar_url: String,
}

pub struct User {
    pub id: Uuid,
    pub oidc: OIDCInfo,
    pub profile: Profile,
    pub created_at: DateTime<Utc>,
    pub profile_synced_at: DateTime<Utc>,
}

pub struct NewUser {
    pub oidc: OIDCInfo,
    pub profile: Profile,
}

#[derive(Debug, thiserror::Error)]
pub enum UserRepositoryError {
    #[error("database engine error: {0}")]
    EngineError(anyhow::Error),
}

#[async_trait]
pub trait UserRepository {
    async fn create(&self, tenant_id: Uuid, user: NewUser) -> Result<User, UserRepositoryError>;

    async fn get(&self, tenant_id: Uuid, id: Uuid) -> Result<Option<User>, UserRepositoryError>;

    async fn update_profile(
        &self,
        tenant_id: Uuid,
        id: Uuid,
        profile: Profile,
    ) -> Result<User, UserRepositoryError>;

    async fn delete(&self, tenant_id: Uuid, id: Uuid) -> Result<Option<User>, UserRepositoryError>;
}

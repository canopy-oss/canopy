use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TenantOidcConfig {
    pub issuer_url: String,
    pub client_id: String,
    pub client_secret: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum AuthConfig {
    Oidc(TenantOidcConfig),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Tenant {
    pub id: Uuid,
    pub auth: AuthConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NewTenant {
    pub auth: AuthConfig,
}

#[derive(Debug, thiserror::Error)]
pub enum TenantRepositoryError {
    #[error("engine error: {0}")]
    EngineError(anyhow::Error),
}

#[async_trait]
pub trait TenantRepository {
    async fn create(&self, new_tenant: NewTenant) -> Result<Tenant, TenantRepositoryError>;

    async fn get(&self, id: Uuid) -> Result<Option<Tenant>, TenantRepositoryError>;

    async fn update_auth_config(
        &self,
        id: Uuid,
        auth: AuthConfig,
    ) -> Result<Tenant, TenantRepositoryError>;

    async fn delete(&self, id: Uuid) -> Result<Option<Tenant>, TenantRepositoryError>;
}

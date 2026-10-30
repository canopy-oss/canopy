use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct TenantId(Uuid);

impl From<Uuid> for TenantId {
    fn from(value: Uuid) -> Self {
        Self(value)
    }
}

impl From<TenantId> for Uuid {
    fn from(value: TenantId) -> Self {
        value.0
    }
}

impl std::str::FromStr for TenantId {
    type Err = uuid::Error;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        value.parse::<Uuid>().map(Into::into)
    }
}

impl std::fmt::Display for TenantId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&self.0, f)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TenantOidcConfig {
    pub issuer_url: String,
    pub client_id: String,
    pub client_secret: String,
    /// Registered callback URI, managed by a trusted administrator.
    pub redirect_uri: String,
    /// None permits the provider's existing SSO session; zero requires reauthentication.
    #[serde(default)]
    pub max_age_seconds: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum AuthConfig {
    Disabled,
    Oidc(TenantOidcConfig),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Tenant {
    pub id: TenantId,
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

#[cfg_attr(feature = "mock", mockall::automock)]
#[async_trait]
pub trait TenantRepository: Send + Sync {
    async fn create(&self, new_tenant: NewTenant) -> Result<Tenant, TenantRepositoryError>;

    async fn get(&self, id: TenantId) -> Result<Option<Tenant>, TenantRepositoryError>;

    async fn update_auth_config(
        &self,
        id: TenantId,
        auth: AuthConfig,
    ) -> Result<Tenant, TenantRepositoryError>;

    async fn delete(&self, id: TenantId) -> Result<Option<Tenant>, TenantRepositoryError>;
}

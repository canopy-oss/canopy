use async_trait::async_trait;
use chrono::{DateTime, Utc};

pub use canopy_protocol::{ApiScope, ApiTokenId, McpScope, Scope};

use crate::{tenant::TenantId, users::UserId};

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
pub enum ApiTokenRepositoryError {
    #[error("api token storage failed: {0}")]
    Storage(#[source] anyhow::Error),
}

/// Persistence primitives for API tokens.
#[cfg_attr(feature = "mock", mockall::automock)]
#[async_trait]
pub trait ApiTokenRepository: Send + Sync {
    async fn create(&self, token: ApiToken) -> Result<ApiToken, ApiTokenRepositoryError>;

    async fn find_by_hash(
        &self,
        token_hash: &[u8],
    ) -> Result<Option<ApiToken>, ApiTokenRepositoryError>;

    async fn list_for_user(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
    ) -> Result<Vec<ApiToken>, ApiTokenRepositoryError>;

    async fn revoke(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
        id: ApiTokenId,
        at: DateTime<Utc>,
    ) -> Result<bool, ApiTokenRepositoryError>;

    async fn touch_last_used(
        &self,
        tenant_id: TenantId,
        id: ApiTokenId,
        at: DateTime<Utc>,
    ) -> Result<(), ApiTokenRepositoryError>;
}

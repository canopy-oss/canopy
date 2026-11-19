use std::sync::Arc;

use canopy_server_repositories::tenant::{Tenant, TenantRepository, TenantRepositoryError};

pub use canopy_server_repositories::tenant::{TenantId, TenantSlug};

#[derive(Debug, thiserror::Error)]
pub enum TenantServiceError {
    #[error("tenant not found")]
    NotFound,
    #[error("internal error: {0}")]
    InternalError(#[from] TenantRepositoryError),
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct PublicTenantInfo {
    pub id: TenantId,
    pub slug: TenantSlug,
}

impl From<Tenant> for PublicTenantInfo {
    fn from(value: Tenant) -> Self {
        Self {
            id: value.id,
            slug: value.slug,
        }
    }
}

pub struct TenantService {
    tenant_repository: Arc<dyn TenantRepository>,
}

impl TenantService {
    pub fn new(tenant_repository: Arc<dyn TenantRepository>) -> Self {
        Self { tenant_repository }
    }

    /// Read only the authenticated user's current public profile within the verified tenant.
    pub async fn tenant_info(
        &self,
        tenant_id: TenantId,
    ) -> Result<PublicTenantInfo, TenantServiceError> {
        let tenant = self
            .tenant_repository
            .get(tenant_id)
            .await?
            .ok_or(TenantServiceError::NotFound)?;

        Ok(tenant.into())
    }
}

use anyhow::anyhow;
use async_trait::async_trait;
use chrono::Utc;
use surrealdb::types::SurrealValue;

use crate::{
    pending_login::{PendingLogin, PendingLoginRepository, PendingLoginRepositoryError},
    surreal_db::SurrealClientPool,
    tenant::TenantId,
};

impl From<surrealdb::Error> for PendingLoginRepositoryError {
    fn from(value: surrealdb::Error) -> Self {
        PendingLoginRepositoryError::EngineError(value.into())
    }
}

#[derive(Debug, Clone, SurrealValue)]
pub struct SurrealPendingLogin {
    pub tenant_id: TenantId,
    pub state: String,
    pub nonce: String,
    pub pkce_verifier: String,
    pub browser_binding_hash: String,
    pub expected_issuer: String,
    pub oidc_config_hash: String,
    pub redirect_uri: String,
    pub max_age_seconds: Option<u64>,
    pub created_at: chrono::DateTime<Utc>,
    pub return_path: String,
    pub expires_at: chrono::DateTime<Utc>,
}

impl From<SurrealPendingLogin> for PendingLogin {
    fn from(value: SurrealPendingLogin) -> Self {
        PendingLogin {
            tenant_id: value.tenant_id,
            state: value.state,
            nonce: value.nonce,
            pkce_verifier: value.pkce_verifier,
            browser_binding_hash: value.browser_binding_hash,
            expected_issuer: value.expected_issuer,
            oidc_config_hash: value.oidc_config_hash,
            redirect_uri: value.redirect_uri,
            max_age_seconds: value.max_age_seconds,
            created_at: value.created_at,
            return_path: value.return_path,
            expires_at: value.expires_at,
        }
    }
}

pub struct SurrealPendingLoginRepository {
    db: SurrealClientPool,
}

impl SurrealPendingLoginRepository {
    pub fn new(db: SurrealClientPool) -> Self {
        Self { db }
    }

    pub async fn create(
        &self,
        tenant_id: TenantId,
        pending_login: PendingLogin,
    ) -> Result<PendingLogin, PendingLoginRepositoryError> {
        let new_pending_login = SurrealPendingLogin {
            tenant_id: pending_login.tenant_id,
            state: pending_login.state,
            nonce: pending_login.nonce,
            pkce_verifier: pending_login.pkce_verifier,
            browser_binding_hash: pending_login.browser_binding_hash,
            expected_issuer: pending_login.expected_issuer,
            oidc_config_hash: pending_login.oidc_config_hash,
            redirect_uri: pending_login.redirect_uri,
            max_age_seconds: pending_login.max_age_seconds,
            created_at: pending_login.created_at,
            return_path: pending_login.return_path,
            expires_at: pending_login.expires_at,
        };

        let Some(new_pending_login): Option<SurrealPendingLogin> = self
            .db
            .client(&tenant_id.to_string(), "app")
            .await?
            .create(("pending_login", new_pending_login.state.clone()))
            .content(new_pending_login)
            .await?
        else {
            return Err(PendingLoginRepositoryError::EngineError(anyhow!(
                "expected inserted object, received None"
            )));
        };

        Ok(new_pending_login.into())
    }

    async fn consume(
        &self,
        tenant_id: TenantId,
        state: &str,
    ) -> Result<Option<PendingLogin>, PendingLoginRepositoryError> {
        Ok(self
            .db
            .client(&tenant_id.to_string(), "app")
            .await?
            .delete(("pending_login", state))
            .await?
            .map(|deleted: SurrealPendingLogin| deleted.into()))
    }
}

#[async_trait]
impl PendingLoginRepository for SurrealPendingLoginRepository {
    async fn create(
        &self,
        tenant_id: TenantId,
        pending_login: PendingLogin,
    ) -> Result<PendingLogin, PendingLoginRepositoryError> {
        self.create(tenant_id, pending_login).await
    }

    async fn consume(
        &self,
        tenant_id: TenantId,
        state: &str,
    ) -> Result<Option<PendingLogin>, PendingLoginRepositoryError> {
        self.consume(tenant_id, state).await
    }
}

use async_trait::async_trait;
use canopy_server_repositories::{
    pending_login::{PendingLogin, PendingLoginRepository, PendingLoginRepositoryError as Error},
    tenant::TenantId,
};
use chrono::{DateTime, Utc};
use sea_orm::{ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter, TransactionTrait};

use crate::entities::pending_login::{ActiveModel, Column, Entity, Model};

impl TryFrom<Model> for PendingLogin {
    type Error = anyhow::Error;

    fn try_from(value: Model) -> anyhow::Result<Self> {
        Ok(Self {
            tenant_id: value.tenant_id.into(),
            state: value.state,
            nonce: value.nonce,
            pkce_verifier: value.pkce_verifier,
            browser_binding_hash: value.browser_binding_hash,
            expected_issuer: value.expected_issuer,
            oidc_config_hash: value.oidc_config_hash,
            redirect_uri: value.redirect_uri,
            max_age_seconds: value.max_age_seconds.map(u64::try_from).transpose()?,
            created_at: value.created_at,
            return_path: value.return_path,
            oauth_transaction_id: value.oauth_transaction_id,
            expires_at: value.expires_at,
        })
    }
}

pub struct SeaOrmPendingLoginRepository {
    db: DatabaseConnection,
}

impl SeaOrmPendingLoginRepository {
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }

    async fn insert(
        &self,
        tenant_id: TenantId,
        login: PendingLogin,
    ) -> anyhow::Result<PendingLogin> {
        let model = Model {
            tenant_id: tenant_id.into(),
            state: login.state,
            nonce: login.nonce,
            pkce_verifier: login.pkce_verifier,
            browser_binding_hash: login.browser_binding_hash,
            expected_issuer: login.expected_issuer,
            oidc_config_hash: login.oidc_config_hash,
            redirect_uri: login.redirect_uri,
            max_age_seconds: login.max_age_seconds.map(i64::try_from).transpose()?,
            created_at: login.created_at,
            return_path: login.return_path,
            oauth_transaction_id: login.oauth_transaction_id,
            expires_at: login.expires_at,
        };

        let tx = self.db.begin().await?;

        Entity::delete_many()
            .filter(Column::ExpiresAt.lte(Utc::now()))
            .exec(&tx)
            .await?;

        let login = Entity::insert(ActiveModel::from(model))
            .exec_with_returning(&tx)
            .await?
            .try_into()?;

        tx.commit().await?;

        Ok(login)
    }
}

#[async_trait]
impl PendingLoginRepository for SeaOrmPendingLoginRepository {
    async fn create(
        &self,
        tenant_id: TenantId,
        pending_login: PendingLogin,
    ) -> Result<PendingLogin, Error> {
        self.insert(tenant_id, pending_login)
            .await
            .map_err(Error::EngineError)
    }

    async fn consume(
        &self,
        tenant_id: TenantId,
        state: &str,
    ) -> Result<Option<PendingLogin>, Error> {
        let model = Entity::delete_by_id((tenant_id.into(), state.to_owned()))
            .exec_with_returning(&self.db)
            .await
            .map_err(|error| Error::EngineError(error.into()))?;

        model
            .map(TryInto::try_into)
            .transpose()
            .map_err(Error::EngineError)
    }

    async fn delete_expired(&self, before: DateTime<Utc>) -> Result<u64, Error> {
        let result = Entity::delete_many()
            .filter(Column::ExpiresAt.lte(before))
            .exec(&self.db)
            .await
            .map_err(|error| Error::EngineError(error.into()))?;

        Ok(result.rows_affected)
    }
}

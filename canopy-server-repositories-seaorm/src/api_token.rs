use async_trait::async_trait;
use canopy_server_repositories::{
    api_token::{
        ApiToken, ApiTokenId, ApiTokenRepository, ApiTokenRepositoryError as Error, Scope,
    },
    tenant::TenantId,
    users::UserId,
};
use chrono::{DateTime, Utc};
use sea_orm::{ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter, QueryOrder, Set};
use uuid::Uuid;

use crate::entities::api_token::{ActiveModel, Column, Entity, Model};

#[derive(Clone)]
pub struct SeaOrmApiTokenRepository {
    db: DatabaseConnection,
}

impl SeaOrmApiTokenRepository {
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }
}

impl TryFrom<ApiToken> for Model {
    type Error = anyhow::Error;

    fn try_from(value: ApiToken) -> anyhow::Result<Self> {
        let scopes: Vec<String> = value.scopes.into_iter().map(String::from).collect();

        Ok(Self {
            tenant_id: value.tenant_id.into(),
            id: value.id.into(),
            user_id: value.user_id.into(),
            name: value.name,
            token_prefix: value.token_prefix,
            token_hash: value.token_hash,
            scopes: serde_json::to_value(scopes)?,
            expires_at: value.expires_at,
            revoked_at: value.revoked_at,
            last_used_at: value.last_used_at,
            created_at: value.created_at,
            created_by: value.created_by.map(Into::into),
        })
    }
}

impl TryFrom<Model> for ApiToken {
    type Error = anyhow::Error;

    fn try_from(value: Model) -> anyhow::Result<Self> {
        let raw_scopes: Vec<String> = serde_json::from_value(value.scopes)?;

        let scopes = raw_scopes
            .into_iter()
            .map(|scope| scope.parse::<Scope>())
            .collect::<Result<Vec<_>, _>>()?;

        Ok(Self {
            id: value.id.into(),
            tenant_id: value.tenant_id.into(),
            user_id: value.user_id.into(),
            name: value.name,
            token_prefix: value.token_prefix,
            token_hash: value.token_hash,
            scopes,
            expires_at: value.expires_at,
            revoked_at: value.revoked_at,
            last_used_at: value.last_used_at,
            created_at: value.created_at,
            created_by: value.created_by.map(Into::into),
        })
    }
}

#[async_trait]
impl ApiTokenRepository for SeaOrmApiTokenRepository {
    async fn create(&self, token: ApiToken) -> Result<ApiToken, Error> {
        let model = Model::try_from(token).map_err(Error::Storage)?;

        let row = Entity::insert(ActiveModel::from(model))
            .exec_with_returning(&self.db)
            .await
            .map_err(|error| Error::Storage(error.into()))?;

        row.try_into().map_err(Error::Storage)
    }

    async fn find_by_hash(&self, token_hash: &[u8]) -> Result<Option<ApiToken>, Error> {
        let row = Entity::find()
            .filter(Column::TokenHash.eq(token_hash.to_vec()))
            .one(&self.db)
            .await
            .map_err(|error| Error::Storage(error.into()))?;

        row.map(TryInto::try_into)
            .transpose()
            .map_err(Error::Storage)
    }

    async fn list_for_user(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
    ) -> Result<Vec<ApiToken>, Error> {
        let rows = Entity::find()
            .filter(Column::TenantId.eq(Uuid::from(tenant_id)))
            .filter(Column::UserId.eq(Uuid::from(user_id)))
            .order_by_desc(Column::CreatedAt)
            .all(&self.db)
            .await
            .map_err(|error| Error::Storage(error.into()))?;

        rows.into_iter()
            .map(TryInto::try_into)
            .collect::<anyhow::Result<Vec<_>>>()
            .map_err(Error::Storage)
    }

    async fn revoke(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
        id: ApiTokenId,
        at: DateTime<Utc>,
    ) -> Result<bool, Error> {
        let result = Entity::update_many()
            .set(ActiveModel {
                revoked_at: Set(Some(at)),
                ..Default::default()
            })
            .filter(Column::TenantId.eq(Uuid::from(tenant_id)))
            .filter(Column::UserId.eq(Uuid::from(user_id)))
            .filter(Column::Id.eq(Uuid::from(id)))
            .filter(Column::RevokedAt.is_null())
            .exec(&self.db)
            .await
            .map_err(|error| Error::Storage(error.into()))?;

        Ok(result.rows_affected > 0)
    }

    async fn touch_last_used(
        &self,
        tenant_id: TenantId,
        id: ApiTokenId,
        at: DateTime<Utc>,
    ) -> Result<(), Error> {
        Entity::update_many()
            .set(ActiveModel {
                last_used_at: Set(Some(at)),
                ..Default::default()
            })
            .filter(Column::TenantId.eq(Uuid::from(tenant_id)))
            .filter(Column::Id.eq(Uuid::from(id)))
            .exec(&self.db)
            .await
            .map_err(|error| Error::Storage(error.into()))?;

        Ok(())
    }
}

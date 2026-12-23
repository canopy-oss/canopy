use async_trait::async_trait;
use canopy_server_repositories::session::{
    Session, SessionRepository, SessionRepositoryError as Error,
};
use chrono::{DateTime, Utc};
use sea_orm::{ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter, Set};
use uuid::Uuid;

use crate::entities::session::{ActiveModel, Column, Entity, Model};

#[derive(Clone)]
pub struct SeaOrmSessionRepository {
    db: DatabaseConnection,
}

impl SeaOrmSessionRepository {
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }
}

impl From<Session> for Model {
    fn from(value: Session) -> Self {
        Self {
            id: value.id,
            tenant_id: value.tenant_id.into(),
            user_id: value.user_id.into(),
            token_hash: value.token_hash,
            identity_provider_issuer: value.identity_provider_issuer,
            authenticated_at: value.authenticated_at,
            created_at: value.created_at,
            expires_at: value.expires_at,
            revoked_at: value.revoked_at,
        }
    }
}

impl From<Model> for Session {
    fn from(value: Model) -> Self {
        Self {
            id: value.id,
            tenant_id: value.tenant_id.into(),
            user_id: value.user_id.into(),
            token_hash: value.token_hash,
            identity_provider_issuer: value.identity_provider_issuer,
            authenticated_at: value.authenticated_at,
            created_at: value.created_at,
            expires_at: value.expires_at,
            revoked_at: value.revoked_at,
        }
    }
}

#[async_trait]
impl SessionRepository for SeaOrmSessionRepository {
    async fn create(&self, session: Session) -> Result<(), Error> {
        Entity::insert(ActiveModel::from(Model::from(session)))
            .exec(&self.db)
            .await
            .map_err(|e| Error::Storage(e.into()))?;

        Ok(())
    }

    async fn find(&self, token_hash: &[u8]) -> Result<Option<Session>, Error> {
        let model = Entity::find()
            .filter(Column::TokenHash.eq(token_hash.to_vec()))
            .one(&self.db)
            .await
            .map_err(|e| Error::Storage(e.into()))?;

        Ok(model.map(Into::into))
    }

    async fn extend(&self, id: Uuid, expires_at: DateTime<Utc>) -> Result<(), Error> {
        Entity::update_many()
            .set(ActiveModel {
                expires_at: Set(expires_at),
                ..Default::default()
            })
            .filter(Column::Id.eq(id))
            .filter(Column::RevokedAt.is_null())
            .filter(Column::ExpiresAt.lt(expires_at))
            .exec(&self.db)
            .await
            .map_err(|e| Error::Storage(e.into()))?;

        Ok(())
    }

    async fn revoke(&self, id: Uuid, at: DateTime<Utc>) -> Result<(), Error> {
        Entity::update_many()
            .set(ActiveModel {
                revoked_at: Set(Some(at)),
                ..Default::default()
            })
            .filter(Column::Id.eq(id))
            .filter(Column::RevokedAt.is_null())
            .exec(&self.db)
            .await
            .map_err(|e| Error::Storage(e.into()))?;

        Ok(())
    }

    async fn revoke_user(
        &self,
        tenant: canopy_server_repositories::tenant::TenantId,
        user: canopy_server_repositories::users::UserId,
        at: DateTime<Utc>,
    ) -> Result<(), Error> {
        Entity::update_many()
            .set(ActiveModel {
                revoked_at: Set(Some(at)),
                ..Default::default()
            })
            .filter(Column::TenantId.eq(Uuid::from(tenant)))
            .filter(Column::UserId.eq(Uuid::from(user)))
            .filter(Column::RevokedAt.is_null())
            .exec(&self.db)
            .await
            .map_err(|e| Error::Storage(e.into()))?;

        Ok(())
    }

    async fn delete_expired(&self, before: DateTime<Utc>) -> Result<(), Error> {
        Entity::delete_many()
            .filter(Column::ExpiresAt.lte(before))
            .exec(&self.db)
            .await
            .map_err(|e| Error::Storage(e.into()))?;

        Ok(())
    }
}

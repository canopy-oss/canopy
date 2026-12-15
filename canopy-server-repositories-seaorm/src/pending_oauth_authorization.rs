use async_trait::async_trait;
use canopy_server_repositories::{
    oauth::{
        OAuthRepositoryError as Error, PendingOAuthAuthorization,
        PendingOAuthAuthorizationRepository,
    },
    tenant::TenantId,
    users::UserId,
};
use chrono::{DateTime, Utc};
use sea_orm::{
    ActiveValue::Set, ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter, sea_query::Expr,
};
use uuid::Uuid;

use crate::entities::oauth_pending_authorization::{ActiveModel, Column, Entity, Model};

impl TryFrom<Model> for PendingOAuthAuthorization {
    type Error = anyhow::Error;

    fn try_from(model: Model) -> anyhow::Result<Self> {
        let scopes: Vec<String> = serde_json::from_value(model.scopes)?;

        Ok(Self {
            id: model.id,
            client_id: model.client_id,
            client_name: model.client_name,
            redirect_uri: model.redirect_uri,
            redirect_uri_was_explicit: model.redirect_uri_was_explicit,
            state: model.state,
            code_challenge: model.code_challenge,
            resource: model.resource,
            scopes,
            browser_binding_hash: model.browser_binding_hash,
            reviewed_tenant_id: model.reviewed_tenant_id.map(TenantId::from),
            reviewed_user_id: model.reviewed_user_id.map(UserId::from),
            reviewed_session_id: model.reviewed_session_id,
            created_at: model.created_at,
            expires_at: model.expires_at,
        })
    }
}

/// SeaORM-backed pending OAuth authorization repository for SQLite and PostgreSQL.
#[derive(Clone)]
pub struct SeaOrmPendingOAuthAuthorizationRepository {
    db: DatabaseConnection,
}

impl SeaOrmPendingOAuthAuthorizationRepository {
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }
}

#[async_trait]
impl PendingOAuthAuthorizationRepository for SeaOrmPendingOAuthAuthorizationRepository {
    async fn record_grant_origin(&self, consent_id: &str, session_id: Uuid) -> Result<(), Error> {
        use crate::entities::oauth_grant_origin::{ActiveModel, Entity};

        Entity::insert(ActiveModel {
            consent_id: Set(consent_id.to_owned()),
            session_id: Set(session_id),
        })
        .on_conflict_do_nothing()
        .exec(&self.db)
        .await
        .map_err(|e| Error::EngineError(e.into()))?;

        Ok(())
    }

    async fn create_pending_authorization(
        &self,
        pending: PendingOAuthAuthorization,
    ) -> Result<PendingOAuthAuthorization, Error> {
        let scopes = serde_json::to_value(&pending.scopes)
            .map_err(|error| Error::EngineError(error.into()))?;

        let active = ActiveModel {
            id: Set(pending.id),
            client_id: Set(pending.client_id),
            client_name: Set(pending.client_name),
            redirect_uri: Set(pending.redirect_uri),
            redirect_uri_was_explicit: Set(pending.redirect_uri_was_explicit),
            state: Set(pending.state),
            code_challenge: Set(pending.code_challenge),
            resource: Set(pending.resource),
            scopes: Set(scopes),
            browser_binding_hash: Set(pending.browser_binding_hash),
            reviewed_tenant_id: Set(pending.reviewed_tenant_id.map(Uuid::from)),
            reviewed_user_id: Set(pending.reviewed_user_id.map(Uuid::from)),
            reviewed_session_id: Set(pending.reviewed_session_id),
            created_at: Set(pending.created_at),
            expires_at: Set(pending.expires_at),
        };

        let inserted = Entity::insert(active)
            .exec_with_returning(&self.db)
            .await
            .map_err(|error| Error::EngineError(error.into()))?;

        inserted.try_into().map_err(Error::EngineError)
    }

    async fn get_pending_authorization(
        &self,
        id: Uuid,
    ) -> Result<Option<PendingOAuthAuthorization>, Error> {
        Entity::find_by_id(id)
            .one(&self.db)
            .await
            .map_err(|error| Error::EngineError(error.into()))?
            .map(TryInto::try_into)
            .transpose()
            .map_err(Error::EngineError)
    }

    async fn bind_pending_authorization_account(
        &self,
        id: Uuid,
        tenant_id: TenantId,
        user_id: UserId,
        session_id: Uuid,
    ) -> Result<bool, Error> {
        let result = Entity::update_many()
            .col_expr(
                Column::ReviewedTenantId,
                Expr::value(Some(Uuid::from(tenant_id))),
            )
            .col_expr(
                Column::ReviewedUserId,
                Expr::value(Some(Uuid::from(user_id))),
            )
            .col_expr(Column::ReviewedSessionId, Expr::value(Some(session_id)))
            .filter(Column::Id.eq(id))
            .exec(&self.db)
            .await
            .map_err(|error| Error::EngineError(error.into()))?;

        Ok(result.rows_affected > 0)
    }

    async fn delete_pending_authorization(
        &self,
        id: Uuid,
    ) -> Result<Option<PendingOAuthAuthorization>, Error> {
        let deleted = Entity::delete_many()
            .filter(Column::Id.eq(id))
            .exec_with_returning(&self.db)
            .await
            .map_err(|error| Error::EngineError(error.into()))?;

        deleted
            .into_iter()
            .next()
            .map(TryInto::try_into)
            .transpose()
            .map_err(Error::EngineError)
    }

    async fn delete_expired_pending_authorizations(
        &self,
        before: DateTime<Utc>,
    ) -> Result<u64, Error> {
        let result = Entity::delete_many()
            .filter(Column::ExpiresAt.lte(before))
            .exec(&self.db)
            .await
            .map_err(|error| Error::EngineError(error.into()))?;

        Ok(result.rows_affected)
    }
}

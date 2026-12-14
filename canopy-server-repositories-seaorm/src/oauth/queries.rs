use canopy_server_repositories::{
    oauth::{
        OAuthAccessToken, OAuthAuthorizationCode, OAuthGrant, OAuthGrantId, OAuthRefreshToken,
        OAuthRepositoryError as Error, PendingOAuthAuthorization,
    },
    tenant::TenantId,
    users::UserId,
};
use chrono::{DateTime, Utc};
use sea_orm::{
    ColumnTrait, Condition, ConnectionTrait, EntityTrait, QueryFilter, QueryOrder, Set,
    sea_query::Expr,
};
use uuid::Uuid;

use crate::entities::{
    oauth_access_token as access_entity, oauth_authorization_code as code_entity,
    oauth_grant as grant_entity, oauth_pending_authorization as pending_entity,
    oauth_refresh_token as refresh_entity,
};

impl TryFrom<pending_entity::Model> for PendingOAuthAuthorization {
    type Error = anyhow::Error;

    fn try_from(value: pending_entity::Model) -> anyhow::Result<Self> {
        let scopes: Vec<String> = serde_json::from_value(value.scopes)?;

        Ok(Self {
            id: value.id,
            client_id: value.client_id,
            client_name: value.client_name,
            redirect_uri: value.redirect_uri,
            state: value.state,
            code_challenge: value.code_challenge,
            resource: value.resource,
            scopes,
            browser_binding_hash: value.browser_binding_hash,
            reviewed_tenant_id: value.reviewed_tenant_id.map(Into::into),
            reviewed_user_id: value.reviewed_user_id.map(Into::into),
            reviewed_session_id: value.reviewed_session_id,
            created_at: value.created_at,
            expires_at: value.expires_at,
        })
    }
}

impl TryFrom<code_entity::Model> for OAuthAuthorizationCode {
    type Error = anyhow::Error;

    fn try_from(value: code_entity::Model) -> anyhow::Result<Self> {
        let scopes: Vec<String> = serde_json::from_value(value.scopes)?;

        Ok(Self {
            code_hash: value.code_hash,
            tenant_id: value.tenant_id.into(),
            user_id: value.user_id.into(),
            client_id: value.client_id,
            client_name: value.client_name,
            redirect_uri: value.redirect_uri,
            code_challenge: value.code_challenge,
            resource: value.resource,
            scopes,
            created_at: value.created_at,
            expires_at: value.expires_at,
            redeemed_at: value.redeemed_at,
            grant_id: value.grant_id.map(Into::into),
        })
    }
}

impl TryFrom<grant_entity::Model> for OAuthGrant {
    type Error = anyhow::Error;

    fn try_from(value: grant_entity::Model) -> anyhow::Result<Self> {
        let scopes: Vec<String> = serde_json::from_value(value.scopes)?;

        Ok(Self {
            id: value.id.into(),
            tenant_id: value.tenant_id.into(),
            user_id: value.user_id.into(),
            client_id: value.client_id,
            client_name: value.client_name,
            resource: value.resource,
            scopes,
            created_at: value.created_at,
            last_used_at: value.last_used_at,
            revoked_at: value.revoked_at,
        })
    }
}

impl TryFrom<access_entity::Model> for OAuthAccessToken {
    type Error = anyhow::Error;

    fn try_from(value: access_entity::Model) -> anyhow::Result<Self> {
        let scopes: Vec<String> = serde_json::from_value(value.scopes)?;

        Ok(Self {
            id: value.id,
            grant_id: value.grant_id.into(),
            token_hash: value.token_hash,
            scopes,
            created_at: value.created_at,
            expires_at: value.expires_at,
        })
    }
}

impl From<refresh_entity::Model> for OAuthRefreshToken {
    fn from(value: refresh_entity::Model) -> Self {
        Self {
            id: value.id,
            grant_id: value.grant_id.into(),
            token_hash: value.token_hash,
            created_at: value.created_at,
            expires_at: value.expires_at,
            used_at: value.used_at,
        }
    }
}

pub(super) async fn create_pending_authorization(
    db: &impl ConnectionTrait,
    pending: PendingOAuthAuthorization,
) -> Result<PendingOAuthAuthorization, Error> {
    let scopes = serde_json::to_value(pending.scopes).map_err(|e| Error::EngineError(e.into()))?;

    let model = pending_entity::Model {
        id: pending.id,
        client_id: pending.client_id,
        client_name: pending.client_name,
        redirect_uri: pending.redirect_uri,
        state: pending.state,
        code_challenge: pending.code_challenge,
        resource: pending.resource,
        scopes,
        browser_binding_hash: pending.browser_binding_hash,
        reviewed_tenant_id: pending.reviewed_tenant_id.map(Into::into),
        reviewed_user_id: pending.reviewed_user_id.map(Into::into),
        reviewed_session_id: pending.reviewed_session_id,
        created_at: pending.created_at,
        expires_at: pending.expires_at,
    };

    pending_entity::Entity::insert(pending_entity::ActiveModel::from(model))
        .exec_with_returning(db)
        .await
        .map_err(|e| Error::EngineError(e.into()))?
        .try_into()
        .map_err(Error::EngineError)
}

pub(super) async fn get_pending_authorization(
    db: &impl ConnectionTrait,
    id: Uuid,
) -> Result<Option<PendingOAuthAuthorization>, Error> {
    let model = pending_entity::Entity::find_by_id(id)
        .one(db)
        .await
        .map_err(|e| Error::EngineError(e.into()))?;

    model
        .map(TryInto::try_into)
        .transpose()
        .map_err(Error::EngineError)
}

pub(super) async fn bind_pending_authorization_account(
    db: &impl ConnectionTrait,
    id: Uuid,
    tenant_id: TenantId,
    user_id: UserId,
    session_id: Uuid,
) -> Result<bool, Error> {
    let result = pending_entity::Entity::update_many()
        .col_expr(
            pending_entity::Column::ReviewedTenantId,
            Expr::value(Uuid::from(tenant_id)),
        )
        .col_expr(
            pending_entity::Column::ReviewedUserId,
            Expr::value(Uuid::from(user_id)),
        )
        .col_expr(
            pending_entity::Column::ReviewedSessionId,
            Expr::value(session_id),
        )
        .filter(pending_entity::Column::Id.eq(id))
        .exec(db)
        .await
        .map_err(|e| Error::EngineError(e.into()))?;

    Ok(result.rows_affected > 0)
}

pub(super) async fn delete_pending_authorization(
    db: &impl ConnectionTrait,
    id: Uuid,
) -> Result<Option<PendingOAuthAuthorization>, Error> {
    let model = pending_entity::Entity::delete_by_id(id)
        .exec_with_returning(db)
        .await
        .map_err(|e| Error::EngineError(e.into()))?;

    model
        .map(TryInto::try_into)
        .transpose()
        .map_err(Error::EngineError)
}

pub(super) async fn delete_expired_pending_authorizations(
    db: &impl ConnectionTrait,
    before: DateTime<Utc>,
) -> Result<u64, Error> {
    let result = pending_entity::Entity::delete_many()
        .filter(pending_entity::Column::ExpiresAt.lte(before))
        .exec(db)
        .await
        .map_err(|e| Error::EngineError(e.into()))?;

    Ok(result.rows_affected)
}

pub(super) async fn create_authorization_code(
    db: &impl ConnectionTrait,
    code: OAuthAuthorizationCode,
) -> Result<OAuthAuthorizationCode, Error> {
    let scopes = serde_json::to_value(code.scopes).map_err(|e| Error::EngineError(e.into()))?;

    let model = code_entity::Model {
        code_hash: code.code_hash,
        tenant_id: code.tenant_id.into(),
        user_id: code.user_id.into(),
        client_id: code.client_id,
        client_name: code.client_name,
        redirect_uri: code.redirect_uri,
        code_challenge: code.code_challenge,
        resource: code.resource,
        scopes,
        created_at: code.created_at,
        expires_at: code.expires_at,
        redeemed_at: code.redeemed_at,
        grant_id: code.grant_id.map(Into::into),
    };

    code_entity::Entity::insert(code_entity::ActiveModel::from(model))
        .exec_with_returning(db)
        .await
        .map_err(|e| Error::EngineError(e.into()))?
        .try_into()
        .map_err(Error::EngineError)
}

pub(super) async fn delete_expired_unredeemed_codes(
    db: &impl ConnectionTrait,
    before: DateTime<Utc>,
) -> Result<u64, Error> {
    let result = code_entity::Entity::delete_many()
        .filter(code_entity::Column::RedeemedAt.is_null())
        .filter(code_entity::Column::ExpiresAt.lte(before))
        .exec(db)
        .await
        .map_err(|e| Error::EngineError(e.into()))?;

    Ok(result.rows_affected)
}

pub(super) async fn find_authorization_code(
    db: &impl ConnectionTrait,
    code_hash: &str,
) -> Result<Option<OAuthAuthorizationCode>, Error> {
    let model = code_entity::Entity::find_by_id(code_hash.to_owned())
        .one(db)
        .await
        .map_err(|e| Error::EngineError(e.into()))?;

    model
        .map(TryInto::try_into)
        .transpose()
        .map_err(Error::EngineError)
}

pub(super) async fn mark_authorization_code_redeemed(
    db: &impl ConnectionTrait,
    code_hash: &str,
    redeemed_at: DateTime<Utc>,
    grant_id: OAuthGrantId,
) -> Result<bool, Error> {
    let result = code_entity::Entity::update_many()
        .col_expr(code_entity::Column::RedeemedAt, Expr::value(redeemed_at))
        .col_expr(
            code_entity::Column::GrantId,
            Expr::value(Uuid::from(grant_id)),
        )
        .filter(code_entity::Column::CodeHash.eq(code_hash))
        .filter(code_entity::Column::RedeemedAt.is_null())
        .exec(db)
        .await
        .map_err(|e| Error::EngineError(e.into()))?;

    Ok(result.rows_affected > 0)
}

pub(super) async fn create_grant(
    db: &impl ConnectionTrait,
    grant: OAuthGrant,
) -> Result<OAuthGrant, Error> {
    let scopes = serde_json::to_value(grant.scopes).map_err(|e| Error::EngineError(e.into()))?;

    let model = grant_entity::Model {
        id: grant.id.into(),
        tenant_id: grant.tenant_id.into(),
        user_id: grant.user_id.into(),
        client_id: grant.client_id,
        client_name: grant.client_name,
        resource: grant.resource,
        scopes,
        created_at: grant.created_at,
        last_used_at: grant.last_used_at,
        revoked_at: grant.revoked_at,
    };

    grant_entity::Entity::insert(grant_entity::ActiveModel::from(model))
        .exec_with_returning(db)
        .await
        .map_err(|e| Error::EngineError(e.into()))?
        .try_into()
        .map_err(Error::EngineError)
}

pub(super) async fn create_access_token(
    db: &impl ConnectionTrait,
    token: OAuthAccessToken,
) -> Result<OAuthAccessToken, Error> {
    let scopes = serde_json::to_value(token.scopes).map_err(|e| Error::EngineError(e.into()))?;

    let model = access_entity::ActiveModel {
        id: Set(token.id),
        grant_id: Set(token.grant_id.into()),
        token_hash: Set(token.token_hash),
        scopes: Set(scopes),
        created_at: Set(token.created_at),
        expires_at: Set(token.expires_at),
    };

    access_entity::Entity::insert(model)
        .exec_with_returning(db)
        .await
        .map_err(|e| Error::EngineError(e.into()))?
        .try_into()
        .map_err(Error::EngineError)
}

pub(super) async fn create_refresh_token(
    db: &impl ConnectionTrait,
    token: OAuthRefreshToken,
) -> Result<OAuthRefreshToken, Error> {
    let model = refresh_entity::ActiveModel {
        id: Set(token.id),
        grant_id: Set(token.grant_id.into()),
        token_hash: Set(token.token_hash),
        created_at: Set(token.created_at),
        expires_at: Set(token.expires_at),
        used_at: Set(token.used_at),
    };

    let inserted = refresh_entity::Entity::insert(model)
        .exec_with_returning(db)
        .await
        .map_err(|e| Error::EngineError(e.into()))?;

    Ok(inserted.into())
}

pub(super) async fn find_access_token_by_hash(
    db: &impl ConnectionTrait,
    token_hash: &str,
) -> Result<Option<(OAuthAccessToken, OAuthGrant)>, Error> {
    let found = access_entity::Entity::find()
        .filter(access_entity::Column::TokenHash.eq(token_hash))
        .find_also_related(grant_entity::Entity)
        .one(db)
        .await
        .map_err(|e| Error::EngineError(e.into()))?;

    let Some((token_model, Some(grant_model))) = found else {
        return Ok(None);
    };

    let token = token_model.try_into().map_err(Error::EngineError)?;
    let grant = grant_model.try_into().map_err(Error::EngineError)?;

    Ok(Some((token, grant)))
}

pub(super) async fn find_refresh_token_by_hash(
    db: &impl ConnectionTrait,
    token_hash: &str,
) -> Result<Option<(OAuthRefreshToken, OAuthGrant)>, Error> {
    let found = refresh_entity::Entity::find()
        .filter(refresh_entity::Column::TokenHash.eq(token_hash))
        .find_also_related(grant_entity::Entity)
        .one(db)
        .await
        .map_err(|e| Error::EngineError(e.into()))?;

    let Some((token_model, Some(grant_model))) = found else {
        return Ok(None);
    };

    let grant = grant_model.try_into().map_err(Error::EngineError)?;

    Ok(Some((token_model.into(), grant)))
}

pub(super) async fn mark_refresh_token_used(
    db: &impl ConnectionTrait,
    token_id: Uuid,
    used_at: DateTime<Utc>,
) -> Result<bool, Error> {
    let result = refresh_entity::Entity::update_many()
        .col_expr(refresh_entity::Column::UsedAt, Expr::value(used_at))
        .filter(refresh_entity::Column::Id.eq(token_id))
        .filter(refresh_entity::Column::UsedAt.is_null())
        .exec(db)
        .await
        .map_err(|e| Error::EngineError(e.into()))?;

    Ok(result.rows_affected > 0)
}

pub(super) async fn revoke_grant(
    db: &impl ConnectionTrait,
    grant_id: OAuthGrantId,
    revoked_at: DateTime<Utc>,
) -> Result<bool, Error> {
    let result = grant_entity::Entity::update_many()
        .col_expr(grant_entity::Column::RevokedAt, Expr::value(revoked_at))
        .filter(grant_entity::Column::Id.eq(Uuid::from(grant_id)))
        .filter(grant_entity::Column::RevokedAt.is_null())
        .exec(db)
        .await
        .map_err(|e| Error::EngineError(e.into()))?;

    Ok(result.rows_affected > 0)
}

pub(super) async fn touch_grant_last_used(
    db: &impl ConnectionTrait,
    grant_id: OAuthGrantId,
    used_at: DateTime<Utc>,
) -> Result<(), Error> {
    grant_entity::Entity::update_many()
        .col_expr(grant_entity::Column::LastUsedAt, Expr::value(used_at))
        .filter(grant_entity::Column::Id.eq(Uuid::from(grant_id)))
        .exec(db)
        .await
        .map_err(|e| Error::EngineError(e.into()))?;

    Ok(())
}

pub(super) async fn touch_grant_last_used_if_stale(
    db: &impl ConnectionTrait,
    grant_id: OAuthGrantId,
    now: DateTime<Utc>,
    stale_before: DateTime<Utc>,
) -> Result<(), Error> {
    grant_entity::Entity::update_many()
        .col_expr(grant_entity::Column::LastUsedAt, Expr::value(now))
        .filter(grant_entity::Column::Id.eq(Uuid::from(grant_id)))
        .filter(
            Condition::any()
                .add(grant_entity::Column::LastUsedAt.is_null())
                .add(grant_entity::Column::LastUsedAt.lt(stale_before)),
        )
        .exec(db)
        .await
        .map_err(|e| Error::EngineError(e.into()))?;

    Ok(())
}

pub(super) async fn list_active_grants(
    db: &impl ConnectionTrait,
    tenant_id: TenantId,
    user_id: UserId,
) -> Result<Vec<OAuthGrant>, Error> {
    let models = grant_entity::Entity::find()
        .filter(grant_entity::Column::TenantId.eq(Uuid::from(tenant_id)))
        .filter(grant_entity::Column::UserId.eq(Uuid::from(user_id)))
        .filter(grant_entity::Column::RevokedAt.is_null())
        .order_by_desc(grant_entity::Column::CreatedAt)
        .all(db)
        .await
        .map_err(|e| Error::EngineError(e.into()))?;

    models
        .into_iter()
        .map(TryInto::try_into)
        .collect::<anyhow::Result<Vec<_>>>()
        .map_err(Error::EngineError)
}

pub(super) async fn revoke_user_grant(
    db: &impl ConnectionTrait,
    tenant_id: TenantId,
    user_id: UserId,
    grant_id: OAuthGrantId,
    revoked_at: DateTime<Utc>,
) -> Result<bool, Error> {
    let result = grant_entity::Entity::update_many()
        .col_expr(grant_entity::Column::RevokedAt, Expr::value(revoked_at))
        .filter(grant_entity::Column::Id.eq(Uuid::from(grant_id)))
        .filter(grant_entity::Column::TenantId.eq(Uuid::from(tenant_id)))
        .filter(grant_entity::Column::UserId.eq(Uuid::from(user_id)))
        .filter(grant_entity::Column::RevokedAt.is_null())
        .exec(db)
        .await
        .map_err(|e| Error::EngineError(e.into()))?;

    Ok(result.rows_affected > 0)
}

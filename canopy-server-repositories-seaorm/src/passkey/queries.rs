use canopy_server_repositories::{
    passkey::{
        NewPasskeySetupToken, NewUserPasskey, PasskeyId, PasskeyRepositoryError as Error,
        PasskeySetupToken, PasskeySetupTokenId, UserPasskey,
    },
    tenant::TenantId,
    users::UserId,
};
use chrono::{DateTime, Utc};
use sea_orm::{
    ColumnTrait, ConnectionTrait, EntityTrait, QueryFilter, QueryOrder, Set, sea_query::Expr,
};
use uuid::Uuid;

use crate::{
    entities::{passkey_setup_token, user_passkey},
    error::passkey_error,
};

impl From<user_passkey::Model> for UserPasskey {
    fn from(model: user_passkey::Model) -> Self {
        Self {
            id: model.id.into(),
            tenant_id: model.tenant_id.into(),
            user_id: model.user_id.into(),
            credential_id: model.credential_id,
            passkey_json: model.passkey_json,
            created_at: model.created_at,
            last_used_at: model.last_used_at,
        }
    }
}

impl From<passkey_setup_token::Model> for PasskeySetupToken {
    fn from(model: passkey_setup_token::Model) -> Self {
        Self {
            id: model.id.into(),
            tenant_id: model.tenant_id.into(),
            user_id: model.user_id.into(),
            token_hash: model.token_hash,
            expires_at: model.expires_at,
            consumed_at: model.consumed_at,
            created_at: model.created_at,
        }
    }
}

pub(super) async fn create_passkey(
    db: &impl ConnectionTrait,
    passkey: NewUserPasskey,
) -> Result<UserPasskey, Error> {
    let model = user_passkey::Model {
        tenant_id: passkey.tenant_id.into(),
        id: Uuid::new_v4(),
        user_id: passkey.user_id.into(),
        credential_id: passkey.credential_id,
        passkey_json: passkey.passkey_json,
        created_at: Utc::now(),
        last_used_at: None,
    };

    let saved = user_passkey::Entity::insert(user_passkey::ActiveModel::from(model))
        .exec_with_returning(db)
        .await
        .map_err(passkey_error)?;

    Ok(saved.into())
}

pub(super) async fn list_passkeys_for_tenant(
    db: &impl ConnectionTrait,
    tenant_id: TenantId,
) -> Result<Vec<UserPasskey>, Error> {
    let rows = user_passkey::Entity::find()
        .filter(user_passkey::Column::TenantId.eq(Uuid::from(tenant_id)))
        .order_by_asc(user_passkey::Column::CreatedAt)
        .all(db)
        .await
        .map_err(passkey_error)?;

    Ok(rows.into_iter().map(Into::into).collect())
}

pub(super) async fn list_passkeys_for_user(
    db: &impl ConnectionTrait,
    tenant_id: TenantId,
    user_id: UserId,
) -> Result<Vec<UserPasskey>, Error> {
    let rows = user_passkey::Entity::find()
        .filter(user_passkey::Column::TenantId.eq(Uuid::from(tenant_id)))
        .filter(user_passkey::Column::UserId.eq(Uuid::from(user_id)))
        .order_by_asc(user_passkey::Column::CreatedAt)
        .all(db)
        .await
        .map_err(passkey_error)?;

    Ok(rows.into_iter().map(Into::into).collect())
}

pub(super) async fn find_passkey_by_credential_id(
    db: &impl ConnectionTrait,
    tenant_id: TenantId,
    credential_id: &[u8],
) -> Result<Option<UserPasskey>, Error> {
    let row = user_passkey::Entity::find()
        .filter(user_passkey::Column::TenantId.eq(Uuid::from(tenant_id)))
        .filter(user_passkey::Column::CredentialId.eq(credential_id.to_vec()))
        .one(db)
        .await
        .map_err(passkey_error)?;

    Ok(row.map(Into::into))
}

pub(super) async fn update_passkey(
    db: &impl ConnectionTrait,
    tenant_id: TenantId,
    id: PasskeyId,
    passkey_json: serde_json::Value,
    last_used_at: DateTime<Utc>,
) -> Result<UserPasskey, Error> {
    let existing = user_passkey::Entity::find_by_id((Uuid::from(tenant_id), Uuid::from(id)))
        .one(db)
        .await
        .map_err(passkey_error)?
        .ok_or(Error::NotFound)?;

    let mut active = user_passkey::ActiveModel::from(existing);
    active.passkey_json = Set(passkey_json);
    active.last_used_at = Set(Some(last_used_at));

    let updated = user_passkey::Entity::update(active)
        .exec(db)
        .await
        .map_err(passkey_error)?;

    Ok(updated.into())
}

pub(super) async fn delete_passkey(
    db: &impl ConnectionTrait,
    tenant_id: TenantId,
    user_id: UserId,
    id: PasskeyId,
) -> Result<bool, Error> {
    let result = user_passkey::Entity::delete_many()
        .filter(user_passkey::Column::TenantId.eq(Uuid::from(tenant_id)))
        .filter(user_passkey::Column::UserId.eq(Uuid::from(user_id)))
        .filter(user_passkey::Column::Id.eq(Uuid::from(id)))
        .exec(db)
        .await
        .map_err(passkey_error)?;

    Ok(result.rows_affected > 0)
}

pub(super) async fn create_setup_token(
    db: &impl ConnectionTrait,
    token: NewPasskeySetupToken,
) -> Result<PasskeySetupToken, Error> {
    let model = passkey_setup_token::Model {
        id: Uuid::new_v4(),
        tenant_id: token.tenant_id.into(),
        user_id: token.user_id.into(),
        token_hash: token.token_hash,
        expires_at: token.expires_at,
        consumed_at: None,
        created_at: Utc::now(),
    };

    let saved = passkey_setup_token::Entity::insert(passkey_setup_token::ActiveModel::from(model))
        .exec_with_returning(db)
        .await
        .map_err(passkey_error)?;

    Ok(saved.into())
}

pub(super) async fn get_setup_token_by_hash(
    db: &impl ConnectionTrait,
    token_hash: &[u8],
) -> Result<Option<PasskeySetupToken>, Error> {
    let row = passkey_setup_token::Entity::find()
        .filter(passkey_setup_token::Column::TokenHash.eq(token_hash.to_vec()))
        .one(db)
        .await
        .map_err(passkey_error)?;

    Ok(row.map(Into::into))
}

pub(super) async fn consume_setup_token(
    db: &impl ConnectionTrait,
    id: PasskeySetupTokenId,
    consumed_at: DateTime<Utc>,
) -> Result<bool, Error> {
    let result = passkey_setup_token::Entity::update_many()
        .col_expr(
            passkey_setup_token::Column::ConsumedAt,
            Expr::value(Some(consumed_at)),
        )
        .filter(passkey_setup_token::Column::Id.eq(Uuid::from(id)))
        .filter(passkey_setup_token::Column::ConsumedAt.is_null())
        .filter(passkey_setup_token::Column::ExpiresAt.gt(consumed_at))
        .exec(db)
        .await
        .map_err(passkey_error)?;

    Ok(result.rows_affected > 0)
}

pub(super) async fn delete_expired_setup_tokens(
    db: &impl ConnectionTrait,
    before: DateTime<Utc>,
) -> Result<u64, Error> {
    let result = passkey_setup_token::Entity::delete_many()
        .filter(passkey_setup_token::Column::ExpiresAt.lte(before))
        .exec(db)
        .await
        .map_err(passkey_error)?;

    Ok(result.rows_affected)
}

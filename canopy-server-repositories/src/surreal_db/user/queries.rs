//! Persistence queries shared by regular and transaction-backed user repositories.

use anyhow::anyhow;
use surrealdb::types::RecordId;

use super::{
    NewSurrealIdentity, SurrealIdentity, SurrealProfile, SurrealStatusUpdate, SurrealUser,
};
use crate::{
    surreal_db::SurrealQuery,
    users::{OIDCInfo, Profile, User, UserId, UserIdentity, UserRepositoryError, UserStatus},
};

pub(super) async fn create<Q: SurrealQuery>(
    query: &Q,
    profile: Profile,
) -> Result<User, UserRepositoryError> {
    let stored: Option<SurrealUser> = query
        .create("user")
        .content(SurrealProfile::from(profile))
        .await?;

    Ok(stored
        .ok_or_else(|| {
            UserRepositoryError::EngineError(anyhow!("expected inserted user, received None"))
        })?
        .into())
}

pub(super) async fn get<Q: SurrealQuery>(
    query: &Q,
    id: UserId,
) -> Result<Option<User>, UserRepositoryError> {
    let stored: Option<SurrealUser> = query.select(RecordId::from(id)).await?;
    Ok(stored.map(Into::into))
}

pub(super) async fn find_by_identity<Q: SurrealQuery>(
    query: &Q,
    identity: &OIDCInfo,
) -> Result<Option<User>, UserRepositoryError> {
    let mut response =
        query
        .query("SELECT VALUE user.* FROM ONLY user_identity WHERE issuer = $issuer AND subject = $subject LIMIT 1")
        .bind(("issuer", identity.issuer.clone()))
        .bind(("subject", identity.subject.clone()))
        .await?
        .check()?;

    let stored: Option<SurrealUser> = response.take(0)?;

    Ok(stored.map(Into::into))
}

pub(super) async fn find_by_email<Q: SurrealQuery>(
    query: &Q,
    email: &str,
) -> Result<Option<User>, UserRepositoryError> {
    let mut response = query
        .query("SELECT * FROM user WHERE email_key = string::lowercase($email)")
        .bind(("email", email.to_owned()))
        .await?
        .check()?;

    let stored: Vec<SurrealUser> = response.take(0)?;
    Ok(stored.into_iter().next().map(Into::into))
}

pub(super) async fn create_identity<Q: SurrealQuery>(
    query: &Q,
    user_id: UserId,
    identity: OIDCInfo,
) -> Result<UserIdentity, UserRepositoryError> {
    let stored: Option<SurrealIdentity> = query
        .create("user_identity")
        .content(NewSurrealIdentity {
            user: user_id,
            issuer: identity.issuer,
            subject: identity.subject,
        })
        .await?;

    Ok(stored
        .ok_or_else(|| UserRepositoryError::EngineError(anyhow!("expected identity mapping")))?
        .into())
}

pub(super) async fn update_profile<Q: SurrealQuery>(
    query: &Q,
    id: UserId,
    profile: Profile,
) -> Result<User, UserRepositoryError> {
    let stored: Option<SurrealUser> = query
        .update(RecordId::from(id))
        .merge(SurrealProfile::from(profile))
        .await?;

    Ok(stored.ok_or(UserRepositoryError::NotFound)?.into())
}

pub(super) async fn update_status<Q: SurrealQuery>(
    query: &Q,
    id: UserId,
    status: UserStatus,
) -> Result<User, UserRepositoryError> {
    let stored: Option<SurrealUser> = query
        .update(RecordId::from(id))
        .merge(SurrealStatusUpdate {
            status: status.into(),
        })
        .await?;

    Ok(stored.ok_or(UserRepositoryError::NotFound)?.into())
}

pub(super) async fn delete<Q: SurrealQuery>(
    query: &Q,
    id: UserId,
) -> Result<Option<User>, UserRepositoryError> {
    let stored: Option<SurrealUser> = query.delete(RecordId::from(id)).await?;

    Ok(stored.map(Into::into))
}

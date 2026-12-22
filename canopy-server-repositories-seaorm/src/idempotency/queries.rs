use canopy_server_repositories::{
    idempotency::{
        ClaimIdempotencyKey, ClaimOutcome, IdempotencyKey, IdempotencyRecord,
        IdempotencyRepositoryError as Error, IdempotencyResponse, IdempotencyScope,
        IdempotencyStatus, PluginStatus, RpcCode,
    },
    plugin::PluginRepositoryError,
};
use chrono::{DateTime, Utc};
use sea_orm::{
    ColumnTrait, Condition, ConnectionTrait, EntityTrait, QueryFilter, TryInsertResult,
    sea_query::Expr,
};
use uuid::Uuid;

use crate::{
    entities::rpc_idempotency_key::{ActiveModel, Column, Entity, Model, ResponseKind, Status},
    error::idempotency_error,
};

impl TryFrom<Model> for IdempotencyRecord {
    type Error = anyhow::Error;

    fn try_from(model: Model) -> anyhow::Result<Self> {
        let key = IdempotencyKey::try_from(model.idempotency_key)?;

        let status = match model.status {
            Status::Processing => {
                let lease_token = model.lease_token.ok_or_else(|| {
                    anyhow::anyhow!("processing idempotency key missing lease_token")
                })?;

                let locked_until = model.locked_until.ok_or_else(|| {
                    anyhow::anyhow!("processing idempotency key missing locked_until")
                })?;

                IdempotencyStatus::Processing {
                    lease_token,
                    locked_until,
                }
            }
            Status::Completed => {
                let kind = model.response_kind.ok_or_else(|| {
                    anyhow::anyhow!("completed idempotency key missing response_kind")
                })?;

                let response = match kind {
                    ResponseKind::Ok => {
                        let raw = model.response_body.ok_or_else(|| {
                            anyhow::anyhow!("completed ok idempotency key missing response_body")
                        })?;

                        let value = serde_json::from_str(&raw)?;

                        IdempotencyResponse::Ok(value)
                    }
                    ResponseKind::PluginError => {
                        let raw_code = model.error_code.ok_or_else(|| {
                            anyhow::anyhow!("completed plugin error missing error_code")
                        })?;

                        let code = RpcCode::try_from(raw_code.as_str()).map_err(|_| {
                            anyhow::anyhow!("unknown stored rpc error code: {raw_code}")
                        })?;

                        let message = model.error_message.unwrap_or_default();

                        let details = model
                            .response_body
                            .map(|raw| serde_json::from_str(&raw))
                            .transpose()?;

                        IdempotencyResponse::PluginError(PluginStatus {
                            code,
                            message,
                            details,
                        })
                    }
                };

                IdempotencyStatus::Completed(response)
            }
        };

        Ok(Self {
            scope: IdempotencyScope {
                tenant_id: model.tenant_id.into(),
                user_id: model.user_id.into(),
                plugin_instance_id: model.plugin_instance_id.into(),
                key,
            },
            request_hash: model.request_hash,
            status,
            created_at: model.created_at,
            expires_at: model.expires_at,
        })
    }
}

fn scope_condition(scope: &IdempotencyScope) -> Condition {
    Condition::all()
        .add(Column::TenantId.eq(Uuid::from(scope.tenant_id)))
        .add(Column::UserId.eq(Uuid::from(scope.user_id)))
        .add(Column::PluginInstanceId.eq(Uuid::from(scope.plugin_instance_id)))
        .add(Column::IdempotencyKey.eq(scope.key.as_str()))
}

pub(crate) async fn claim(
    db: &impl ConnectionTrait,
    claim: ClaimIdempotencyKey,
) -> Result<ClaimOutcome, Error> {
    let model = Model {
        tenant_id: claim.scope.tenant_id.into(),
        user_id: claim.scope.user_id.into(),
        plugin_instance_id: claim.scope.plugin_instance_id.into(),
        idempotency_key: claim.scope.key.as_str().to_owned(),
        request_hash: claim.request_hash,
        status: Status::Processing,
        lease_token: Some(claim.lease_token),
        locked_until: Some(claim.locked_until),
        response_kind: None,
        response_body: None,
        error_code: None,
        error_message: None,
        created_at: claim.created_at,
        expires_at: claim.expires_at,
    };

    let inserted = Entity::insert(ActiveModel::from(model))
        .on_conflict_do_nothing()
        .exec(db)
        .await
        .map_err(idempotency_error)?;

    match inserted {
        TryInsertResult::Inserted(_) => Ok(ClaimOutcome::Acquired),
        TryInsertResult::Conflicted | TryInsertResult::Empty => {
            let existing = Entity::find()
                .filter(scope_condition(&claim.scope))
                .one(db)
                .await
                .map_err(idempotency_error)?
                .ok_or(Error::TransactionConflict)?;

            let record = IdempotencyRecord::try_from(existing).map_err(Error::Storage)?;

            Ok(ClaimOutcome::Existing(record))
        }
    }
}

pub(crate) async fn reclaim(
    db: &impl ConnectionTrait,
    scope: &IdempotencyScope,
    now: DateTime<Utc>,
    lease_token: Uuid,
    locked_until: DateTime<Utc>,
    expires_at: DateTime<Utc>,
) -> Result<bool, Error> {
    let result = Entity::update_many()
        .col_expr(Column::LeaseToken, Expr::value(Some(lease_token)))
        .col_expr(Column::LockedUntil, Expr::value(Some(locked_until)))
        .col_expr(Column::ExpiresAt, Expr::value(expires_at))
        .filter(scope_condition(scope))
        .filter(Column::Status.eq(Status::Processing))
        .filter(Column::LockedUntil.lte(now))
        .exec(db)
        .await
        .map_err(idempotency_error)?;

    Ok(result.rows_affected > 0)
}

pub(crate) async fn complete(
    db: &impl ConnectionTrait,
    scope: &IdempotencyScope,
    lease_token: Uuid,
    response: IdempotencyResponse,
) -> Result<bool, Error> {
    let (response_kind, response_body, error_code, error_message) = match response {
        IdempotencyResponse::Ok(value) => {
            let body =
                serde_json::to_string(&value).map_err(|error| Error::Storage(error.into()))?;

            (ResponseKind::Ok, Some(body), None, None)
        }
        IdempotencyResponse::PluginError(status) => {
            let body = status
                .details
                .map(|details| serde_json::to_string(&details))
                .transpose()
                .map_err(|error| Error::Storage(error.into()))?;

            (
                ResponseKind::PluginError,
                body,
                Some(status.code.as_str().to_owned()),
                Some(status.message),
            )
        }
    };

    let result = Entity::update_many()
        .col_expr(Column::Status, Expr::value(Status::Completed))
        .col_expr(Column::LeaseToken, Expr::value(Option::<Uuid>::None))
        .col_expr(
            Column::LockedUntil,
            Expr::value(Option::<DateTime<Utc>>::None),
        )
        .col_expr(Column::ResponseKind, Expr::value(Some(response_kind)))
        .col_expr(Column::ResponseBody, Expr::value(response_body))
        .col_expr(Column::ErrorCode, Expr::value(error_code))
        .col_expr(Column::ErrorMessage, Expr::value(error_message))
        .filter(scope_condition(scope))
        .filter(Column::Status.eq(Status::Processing))
        .filter(Column::LeaseToken.eq(lease_token))
        .exec(db)
        .await
        .map_err(idempotency_error)?;

    Ok(result.rows_affected > 0)
}

pub(crate) async fn release(
    db: &impl ConnectionTrait,
    scope: &IdempotencyScope,
    lease_token: Uuid,
) -> Result<bool, Error> {
    let result = Entity::delete_many()
        .filter(scope_condition(scope))
        .filter(Column::Status.eq(Status::Processing))
        .filter(Column::LeaseToken.eq(lease_token))
        .exec(db)
        .await
        .map_err(idempotency_error)?;

    Ok(result.rows_affected > 0)
}

pub(crate) async fn delete_expired(
    db: &impl ConnectionTrait,
    before: DateTime<Utc>,
) -> Result<u64, Error> {
    let result = Entity::delete_many()
        .filter(Column::ExpiresAt.lte(before))
        .exec(db)
        .await
        .map_err(idempotency_error)?;

    Ok(result.rows_affected)
}

pub(crate) fn map_to_plugin_error(error: Error) -> PluginRepositoryError {
    match error {
        Error::TransactionConflict => PluginRepositoryError::TransactionConflict,
        Error::NotFound => PluginRepositoryError::NotFound,
        Error::Storage(error) => PluginRepositoryError::EngineError(error),
    }
}

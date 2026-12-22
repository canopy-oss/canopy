use canopy_server_repositories::{
    plugin::PluginRepositoryError,
    task::{ClaimedTask, NewTask, TaskId, TaskOutcome, TaskRepositoryError as Error},
};
use chrono::{DateTime, Duration, Utc};
use sea_orm::{
    ColumnTrait, Condition, ConnectionTrait, DbBackend, EntityTrait, QueryFilter, QueryOrder,
    QuerySelect, Statement,
    sea_query::{Expr, OnConflict},
};
use uuid::Uuid;

use crate::{
    entities::task::{ActiveModel, Column, Entity, Model, Status},
    error::{is_unique_violation, task_error},
};

const CLAIM_CANDIDATE_LIMIT: u64 = 16;

pub(crate) async fn enqueue(
    db: &impl ConnectionTrait,
    tasks: Vec<NewTask>,
) -> Result<Vec<TaskId>, Error> {
    if tasks.is_empty() {
        return Ok(Vec::new());
    }

    let base_time = Utc::now();
    let mut ids = Vec::with_capacity(tasks.len());
    let mut models = Vec::with_capacity(tasks.len());

    for (index, task) in tasks.into_iter().enumerate() {
        let id = TaskId::new();

        let payload =
            serde_json::to_string(&task.payload).map_err(|error| Error::Storage(error.into()))?;

        let max_attempts = i32::try_from(task.max_attempts.max(1))
            .map_err(|error| Error::Storage(error.into()))?;

        let created_at = base_time + Duration::microseconds(index as i64);

        ids.push(id);

        models.push(ActiveModel::from(Model {
            id: id.into(),
            tenant_id: task.tenant_id.into(),
            kind: task.kind,
            ordering_key: task.ordering_key,
            dedupe_key: task.dedupe_key,
            payload,
            status: Status::Pending,
            attempts: 0,
            max_attempts,
            available_at: task.available_at,
            lease_token: None,
            leased_until: None,
            last_error: None,
            created_at,
            completed_at: None,
        }));
    }

    Entity::insert_many(models)
        .on_conflict(OnConflict::new().do_nothing().to_owned())
        .exec_without_returning(db)
        .await
        .map_err(task_error)?;

    Ok(ids)
}

pub(crate) async fn claim_next(
    db: &impl ConnectionTrait,
    now: DateTime<Utc>,
    lease_token: Uuid,
    leased_until: DateTime<Utc>,
) -> Result<Option<ClaimedTask>, Error> {
    let eligible_status = Condition::any()
        .add(
            Condition::all()
                .add(Column::Status.eq(Status::Pending))
                .add(Column::AvailableAt.lte(now)),
        )
        .add(
            Condition::all()
                .add(Column::Status.eq(Status::Processing))
                .add(Column::LeasedUntil.lte(now)),
        );

    let fifo_guard = Condition::any()
        .add(Column::OrderingKey.is_null())
        .add(Expr::cust(
            "NOT EXISTS (
                SELECT 1 FROM tasks AS prev
                WHERE prev.ordering_key = tasks.ordering_key
                  AND prev.status IN ('pending', 'processing')
                  AND (
                      prev.created_at < tasks.created_at
                      OR (prev.created_at = tasks.created_at AND prev.id < tasks.id)
                  )
            )",
        ));

    let candidates = Entity::find()
        .filter(eligible_status)
        .filter(fifo_guard)
        .order_by_asc(Column::CreatedAt)
        .order_by_asc(Column::Id)
        .limit(CLAIM_CANDIDATE_LIMIT)
        .all(db)
        .await
        .map_err(task_error)?;

    for candidate in candidates {
        let next_attempts = candidate.attempts.saturating_add(1);

        let update = match candidate.status {
            Status::Pending => Entity::update_many()
                .col_expr(Column::Status, Expr::value(Status::Processing))
                .col_expr(Column::Attempts, Expr::value(next_attempts))
                .col_expr(Column::LeaseToken, Expr::value(Some(lease_token)))
                .col_expr(Column::LeasedUntil, Expr::value(Some(leased_until)))
                .filter(Column::Id.eq(candidate.id))
                .filter(Column::Status.eq(Status::Pending))
                .filter(Column::AvailableAt.lte(now)),
            Status::Processing => Entity::update_many()
                .col_expr(Column::Attempts, Expr::value(next_attempts))
                .col_expr(Column::LeaseToken, Expr::value(Some(lease_token)))
                .col_expr(Column::LeasedUntil, Expr::value(Some(leased_until)))
                .filter(Column::Id.eq(candidate.id))
                .filter(Column::Status.eq(Status::Processing))
                .filter(Column::LeasedUntil.lte(now))
                .filter(Column::LeaseToken.eq(candidate.lease_token)),
            Status::Completed | Status::Failed => continue,
        };

        let result = match update.exec(db).await {
            Ok(result) => result,
            Err(error) if is_unique_violation(&error) => continue,
            Err(error) => return Err(task_error(error)),
        };

        if result.rows_affected == 1 {
            let payload = serde_json::from_str(&candidate.payload)
                .map_err(|error| Error::Storage(error.into()))?;

            return Ok(Some(ClaimedTask {
                id: candidate.id.into(),
                tenant_id: candidate.tenant_id.into(),
                kind: candidate.kind,
                ordering_key: candidate.ordering_key,
                payload,
                attempts: u32::try_from(next_attempts).unwrap_or(u32::MAX),
                max_attempts: u32::try_from(candidate.max_attempts.max(1)).unwrap_or(1),
                lease_token,
                created_at: candidate.created_at,
            }));
        }
    }

    Ok(None)
}

pub(crate) async fn heartbeat(
    db: &impl ConnectionTrait,
    id: TaskId,
    lease_token: Uuid,
    leased_until: DateTime<Utc>,
) -> Result<bool, Error> {
    let result = Entity::update_many()
        .col_expr(Column::LeasedUntil, Expr::value(Some(leased_until)))
        .filter(Column::Id.eq(Uuid::from(id)))
        .filter(Column::Status.eq(Status::Processing))
        .filter(Column::LeaseToken.eq(lease_token))
        .exec(db)
        .await
        .map_err(task_error)?;

    Ok(result.rows_affected > 0)
}

pub(crate) async fn finish(
    db: &impl ConnectionTrait,
    id: TaskId,
    lease_token: Uuid,
    outcome: TaskOutcome,
) -> Result<bool, Error> {
    let mut update = Entity::update_many()
        .col_expr(Column::LeaseToken, Expr::value(Option::<Uuid>::None))
        .col_expr(
            Column::LeasedUntil,
            Expr::value(Option::<DateTime<Utc>>::None),
        )
        .filter(Column::Id.eq(Uuid::from(id)))
        .filter(Column::Status.eq(Status::Processing))
        .filter(Column::LeaseToken.eq(lease_token));

    update = match outcome {
        TaskOutcome::Completed { completed_at } => update
            .col_expr(Column::Status, Expr::value(Status::Completed))
            .col_expr(Column::CompletedAt, Expr::value(Some(completed_at))),
        TaskOutcome::Retry {
            available_at,
            error,
        } => update
            .col_expr(Column::Status, Expr::value(Status::Pending))
            .col_expr(Column::AvailableAt, Expr::value(available_at))
            .col_expr(Column::LastError, Expr::value(Some(error))),
        TaskOutcome::Failed {
            completed_at,
            error,
        } => update
            .col_expr(Column::Status, Expr::value(Status::Failed))
            .col_expr(Column::CompletedAt, Expr::value(Some(completed_at)))
            .col_expr(Column::LastError, Expr::value(Some(error))),
    };

    let result = update.exec(db).await.map_err(task_error)?;

    Ok(result.rows_affected > 0)
}

pub(crate) async fn delete_terminal_before(
    db: &impl ConnectionTrait,
    before: DateTime<Utc>,
    limit: u64,
) -> Result<u64, Error> {
    let limit = i64::try_from(limit).unwrap_or(i64::MAX);

    let statement = match db.get_database_backend() {
        DbBackend::Postgres => Statement::from_sql_and_values(
            DbBackend::Postgres,
            "DELETE FROM tasks
             WHERE ctid IN (
                 SELECT ctid FROM tasks
                 WHERE status IN ('completed', 'failed')
                   AND completed_at <= $1
                 LIMIT $2
             )",
            [before.into(), limit.into()],
        ),
        backend => Statement::from_sql_and_values(
            backend,
            "DELETE FROM tasks
             WHERE rowid IN (
                 SELECT rowid FROM tasks
                 WHERE status IN ('completed', 'failed')
                   AND completed_at <= ?1
                 LIMIT ?2
             )",
            [before.into(), limit.into()],
        ),
    };

    let result = db.execute_raw(statement).await.map_err(task_error)?;

    Ok(result.rows_affected())
}

pub(crate) fn map_to_plugin_error(error: Error) -> PluginRepositoryError {
    match error {
        Error::TransactionConflict => PluginRepositoryError::TransactionConflict,
        Error::NotFound => PluginRepositoryError::NotFound,
        Error::Storage(error) => PluginRepositoryError::EngineError(error),
    }
}

use async_trait::async_trait;
use canopy_server_repositories::task::{
    ClaimedTask, NewTask, TaskId, TaskOutcome, TaskRepository, TaskRepositoryError as Error,
};
use chrono::{DateTime, Utc};
use sea_orm::DatabaseConnection;
use uuid::Uuid;

pub(crate) mod queries;

#[derive(Clone)]
pub struct SeaOrmTaskRepository {
    db: DatabaseConnection,
}

impl SeaOrmTaskRepository {
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }
}

#[async_trait]
impl TaskRepository for SeaOrmTaskRepository {
    async fn enqueue(&self, tasks: Vec<NewTask>) -> Result<Vec<TaskId>, Error> {
        queries::enqueue(&self.db, tasks).await
    }

    async fn claim_next(
        &self,
        now: DateTime<Utc>,
        lease_token: Uuid,
        leased_until: DateTime<Utc>,
    ) -> Result<Option<ClaimedTask>, Error> {
        queries::claim_next(&self.db, now, lease_token, leased_until).await
    }

    async fn heartbeat(
        &self,
        id: TaskId,
        lease_token: Uuid,
        leased_until: DateTime<Utc>,
    ) -> Result<bool, Error> {
        queries::heartbeat(&self.db, id, lease_token, leased_until).await
    }

    async fn finish(
        &self,
        id: TaskId,
        lease_token: Uuid,
        outcome: TaskOutcome,
    ) -> Result<bool, Error> {
        queries::finish(&self.db, id, lease_token, outcome).await
    }

    async fn delete_terminal_before(
        &self,
        before: DateTime<Utc>,
        limit: u64,
    ) -> Result<u64, Error> {
        queries::delete_terminal_before(&self.db, before, limit).await
    }
}

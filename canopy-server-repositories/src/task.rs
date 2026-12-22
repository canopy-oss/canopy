use async_trait::async_trait;
use canopy_protocol::TenantId;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

/// Unique identifier for a queued background task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct TaskId(Uuid);

impl TaskId {
    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }
}

impl Default for TaskId {
    fn default() -> Self {
        Self::new()
    }
}

impl From<Uuid> for TaskId {
    fn from(value: Uuid) -> Self {
        Self(value)
    }
}

impl From<TaskId> for Uuid {
    fn from(value: TaskId) -> Self {
        value.0
    }
}

impl std::fmt::Display for TaskId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

/// Parameters for enqueueing a new background task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewTask {
    pub tenant_id: TenantId,
    pub kind: String,
    pub ordering_key: Option<String>,
    pub dedupe_key: Option<String>,
    pub payload: Value,
    pub max_attempts: u32,
    pub available_at: DateTime<Utc>,
}

/// Active leased task claimed by a worker for execution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaimedTask {
    pub id: TaskId,
    pub tenant_id: TenantId,
    pub kind: String,
    pub ordering_key: Option<String>,
    pub payload: Value,
    pub attempts: u32,
    pub max_attempts: u32,
    pub lease_token: Uuid,
    pub created_at: DateTime<Utc>,
}

/// Terminal or retry transition applied to an in-flight task when releasing its lease.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskOutcome {
    Completed {
        completed_at: DateTime<Utc>,
    },
    Retry {
        available_at: DateTime<Utc>,
        error: String,
    },
    Failed {
        completed_at: DateTime<Utc>,
        error: String,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum TaskRepositoryError {
    #[error("task transaction conflicted")]
    TransactionConflict,
    #[error("referenced tenant was not found")]
    NotFound,
    #[error("task storage error: {0}")]
    Storage(#[source] anyhow::Error),
}

/// Persistence primitives for the durable transactional task queue.
#[cfg_attr(feature = "mock", mockall::automock)]
#[async_trait]
pub trait TaskRepository: Send + Sync {
    /// Inserts `tasks` into the queue, returning their generated identifiers in order.
    async fn enqueue(&self, tasks: Vec<NewTask>) -> Result<Vec<TaskId>, TaskRepositoryError>;

    /// Claims the next eligible task, enforcing per-`ordering_key` FIFO and active-lease exclusivity.
    async fn claim_next(
        &self,
        now: DateTime<Utc>,
        lease_token: Uuid,
        leased_until: DateTime<Utc>,
    ) -> Result<Option<ClaimedTask>, TaskRepositoryError>;

    /// Extends the lease on an in-flight task matching `lease_token`.
    async fn heartbeat(
        &self,
        id: TaskId,
        lease_token: Uuid,
        leased_until: DateTime<Utc>,
    ) -> Result<bool, TaskRepositoryError>;

    /// Applies `outcome` to an in-flight task matching `lease_token` and releases its lease.
    async fn finish(
        &self,
        id: TaskId,
        lease_token: Uuid,
        outcome: TaskOutcome,
    ) -> Result<bool, TaskRepositoryError>;

    /// Deletes up to `limit` completed or failed tasks whose `completed_at <= before`.
    async fn delete_terminal_before(
        &self,
        before: DateTime<Utc>,
        limit: u64,
    ) -> Result<u64, TaskRepositoryError>;
}

use std::{sync::Arc, time::Duration};

use async_trait::async_trait;
use canopy_protocol::TenantId;
use canopy_server_event_bus::EventBus;
use canopy_server_repositories::{
    idempotency::IdempotencyRepository,
    oauth::PendingOAuthAuthorizationRepository,
    pending_login::PendingLoginRepository,
    plugin::PluginRepository,
    task::{NewTask, TaskId, TaskRepository},
};
use chrono::{DateTime, Utc};
use serde::{Serialize, de::DeserializeOwned};
use tokio::sync::Notify;

use crate::{
    acp::{
        AcpService,
        tasks::{AcpPromptHandler, AcpStartSessionHandler},
    },
    authn::{
        SessionService,
        oauth::Storage,
        tasks::{SweepOAuthStorage, SweepPendingLogins, SweepPendingOAuth, SweepSessions},
    },
    idempotency::tasks::SweepIdempotencyKeys,
    live::{CompactLiveObjectHandler, LiveObjectEffectHandler, LiveObjectService},
    object_storage::{ObjectKey, ObjectStorage},
    plugins::SweepPluginBlobs,
    rpc::tasks::PluginEventHandler,
};

pub mod config;
mod sweep;

pub use config::WorkerSweeps;
pub use sweep::{SweepTerminalTasks, SweepTerminalTasksConfig};

pub const DEFAULT_TASK_MAX_ATTEMPTS: u32 = 5;

/// Typed background task payload that defines its wire kind and optional FIFO ordering key.
pub trait Task: Serialize + DeserializeOwned + Send + Sync + 'static {
    const KIND: &'static str;

    fn ordering_key(&self) -> Option<String> {
        None
    }

    fn max_attempts(&self) -> u32 {
        DEFAULT_TASK_MAX_ATTEMPTS
    }
}

/// Error returned by a [`TaskHandler`] distinguishing retryable from permanent failures.
#[derive(Debug, thiserror::Error)]
pub enum TaskError {
    #[error("retryable task error: {0}")]
    Retryable(#[source] anyhow::Error),
    #[error("permanent task error: {0}")]
    Permanent(#[source] anyhow::Error),
}

/// Metadata passed to a [`TaskHandler`] for the currently claimed task.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TaskContext {
    pub id: TaskId,
    pub tenant_id: TenantId,
}

/// Typed handler for a single [`Task`] kind.
#[async_trait]
pub trait TaskHandler<T: Task>: Send + Sync + 'static {
    async fn handle(&self, ctx: TaskContext, task: T) -> Result<(), TaskError>;

    /// Hook invoked when a retryable task exhausts `max_attempts` and is marked permanently failed.
    async fn on_exhausted(&self, _ctx: TaskContext, _task: T) {}
}

/// Periodic background task executed on a fixed interval.
#[async_trait]
pub trait ScheduledTask: Send + Sync + 'static {
    fn name(&self) -> &'static str;

    fn interval(&self) -> Duration;

    async fn run(&self) -> anyhow::Result<()>;
}

/// Sink that registers typed [`TaskHandler`]s and periodic [`ScheduledTask`]s.
pub trait TaskRegistry: Sized {
    fn register_task<T: Task, H: TaskHandler<T>>(self, handler: H) -> Self;

    fn register_scheduled<S: ScheduledTask>(self, task: S) -> Self;
}

/// Dependencies required to register all Canopy background task handlers and sweepers.
pub struct CanopyTasks<O: Storage + Send + Sync + 'static> {
    pub tasks: Arc<dyn TaskRepository>,
    pub idempotency: Arc<dyn IdempotencyRepository>,
    pub live: Arc<LiveObjectService>,
    pub events: Arc<dyn EventBus>,
    pub acp: Arc<AcpService>,
    pub sessions: Arc<SessionService>,
    pub oauth_store: Arc<O>,
    pub pending_oauth: Arc<dyn PendingOAuthAuthorizationRepository>,
    pub pending_logins: Arc<dyn PendingLoginRepository>,
    pub plugins: Arc<dyn PluginRepository>,
    pub object_storage: Arc<dyn ObjectStorage>,
    pub plugin_storage_prefix: ObjectKey,
    pub wakeup: Option<Arc<Notify>>,
    pub sweep_expired: bool,
    pub sweeps: WorkerSweeps,
}

/// Registers every Canopy task handler and (when enabled) periodic sweeper on `registry`.
pub fn register_canopy_tasks<R: TaskRegistry, O: Storage + Send + Sync + 'static>(
    registry: R,
    deps: CanopyTasks<O>,
) -> R {
    let mut registry = registry
        .register_task(PluginEventHandler::new(
            deps.events,
            Arc::clone(&deps.acp),
            Arc::clone(&deps.tasks),
            deps.wakeup,
        ))
        .register_task(AcpStartSessionHandler::new(Arc::clone(&deps.acp)))
        .register_task(AcpPromptHandler::new(deps.acp))
        .register_task(LiveObjectEffectHandler::new(Arc::clone(&deps.live)))
        .register_task(CompactLiveObjectHandler::new(deps.live));

    if deps.sweep_expired {
        registry = registry
            .register_scheduled(SweepIdempotencyKeys::new(
                deps.idempotency,
                deps.sweeps.idempotency_keys,
            ))
            .register_scheduled(SweepTerminalTasks::new(
                deps.tasks,
                deps.sweeps.terminal_tasks,
            ))
            .register_scheduled(SweepSessions::new(deps.sessions, deps.sweeps.sessions))
            .register_scheduled(SweepOAuthStorage::new(
                deps.oauth_store,
                deps.sweeps.oauth_storage,
            ))
            .register_scheduled(SweepPendingOAuth::new(
                deps.pending_oauth,
                deps.sweeps.pending_oauth,
            ))
            .register_scheduled(SweepPendingLogins::new(
                deps.pending_logins,
                deps.sweeps.pending_logins,
            ))
            .register_scheduled(SweepPluginBlobs::new(
                deps.plugins,
                deps.object_storage,
                deps.plugin_storage_prefix,
                deps.sweeps.plugin_blobs,
            ));
    }

    registry
}

/// Serializes a typed [`Task`] into a generic [`NewTask`] ready for persistence.
pub fn into_new_task<T: Task>(
    tenant_id: TenantId,
    task: &T,
    available_at: DateTime<Utc>,
) -> Result<NewTask, serde_json::Error> {
    Ok(NewTask {
        tenant_id,
        kind: T::KIND.to_owned(),
        ordering_key: task.ordering_key(),
        dedupe_key: None,
        payload: serde_json::to_value(task)?,
        max_attempts: task.max_attempts(),
        available_at,
    })
}

#[cfg(test)]
mod tests {
    use serde::{Deserialize, Serialize};
    use uuid::Uuid;

    use super::*;

    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    struct SampleTask {
        value: String,
    }

    impl Task for SampleTask {
        const KIND: &'static str = "sample_task";

        fn ordering_key(&self) -> Option<String> {
            Some(format!("sample:{}", self.value))
        }
    }

    #[test]
    fn into_new_task_preserves_kind_ordering_key_and_payload_round_trip() {
        let tenant_id = TenantId::from(Uuid::from_u128(1));
        let now = Utc::now();

        let task = SampleTask {
            value: "abc".into(),
        };

        let persisted = into_new_task(tenant_id, &task, now).unwrap();

        assert_eq!(persisted.tenant_id, tenant_id);
        assert_eq!(persisted.kind, "sample_task");
        assert_eq!(persisted.ordering_key.as_deref(), Some("sample:abc"));
        assert_eq!(persisted.max_attempts, DEFAULT_TASK_MAX_ATTEMPTS);
        assert_eq!(persisted.available_at, now);

        assert_eq!(
            serde_json::from_value::<SampleTask>(persisted.payload).unwrap(),
            task,
        );
    }
}

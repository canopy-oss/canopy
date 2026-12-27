use std::{
    collections::HashMap,
    marker::PhantomData,
    sync::Arc,
    time::{Duration, Instant},
};

use async_trait::async_trait;
use backon::{BackoffBuilder, ExponentialBuilder};
use canopy_server_repositories::task::{ClaimedTask, TaskOutcome, TaskRepository};
use canopy_services::tasks::Task;
use chrono::{Duration as ChronoDuration, Utc};
use tokio::sync::{Notify, Semaphore};
use tokio_util::sync::CancellationToken;
use tracing::Instrument;
use uuid::Uuid;

use crate::{TaskContext, TaskError, TaskHandler, TaskWorkerConfig};

#[async_trait]
pub(crate) trait ErasedTaskHandler: Send + Sync {
    async fn handle(&self, task: &ClaimedTask) -> Result<(), TaskError>;

    async fn on_exhausted(&self, task: &ClaimedTask);
}

struct TypedHandlerAdapter<T, H> {
    handler: H,
    _task: PhantomData<fn() -> T>,
}

#[async_trait]
impl<T: Task, H: TaskHandler<T>> ErasedTaskHandler for TypedHandlerAdapter<T, H> {
    async fn handle(&self, task: &ClaimedTask) -> Result<(), TaskError> {
        let typed: T = serde_json::from_value(task.payload.clone())
            .map_err(|error| TaskError::Permanent(error.into()))?;

        let ctx = TaskContext {
            id: task.id,
            tenant_id: task.tenant_id,
        };

        self.handler.handle(ctx, typed).await
    }

    async fn on_exhausted(&self, task: &ClaimedTask) {
        if let Ok(typed) = serde_json::from_value::<T>(task.payload.clone()) {
            let ctx = TaskContext {
                id: task.id,
                tenant_id: task.tenant_id,
            };

            self.handler.on_exhausted(ctx, typed).await;
        }
    }
}

/// Durable task queue worker executing registered [`TaskHandler`] implementations.
pub struct TaskWorker {
    repository: Arc<dyn TaskRepository>,
    handlers: Arc<HashMap<&'static str, Arc<dyn ErasedTaskHandler>>>,
    config: TaskWorkerConfig,
    wakeup: Option<Arc<Notify>>,
}

impl TaskWorker {
    pub fn new(
        repository: Arc<dyn TaskRepository>,
        config: TaskWorkerConfig,
        wakeup: Option<Arc<Notify>>,
    ) -> Self {
        Self {
            repository,
            handlers: Arc::new(HashMap::new()),
            config,
            wakeup,
        }
    }

    pub fn with_handler<T: Task, H: TaskHandler<T>>(mut self, handler: H) -> Self {
        let handlers = Arc::make_mut(&mut self.handlers);

        handlers.insert(
            T::KIND,
            Arc::new(TypedHandlerAdapter {
                handler,
                _task: PhantomData,
            }),
        );

        self
    }

    /// Runs the claim-and-execute loop until `shutdown` is cancelled and in-flight tasks drain.
    pub async fn run(self, shutdown: CancellationToken) {
        let concurrency = self.config.concurrency.max(1);
        let semaphore = Arc::new(Semaphore::new(concurrency));

        let lease_duration = ChronoDuration::from_std(self.config.lease_duration)
            .unwrap_or_else(|_| ChronoDuration::seconds(60));

        loop {
            let permit = tokio::select! {
                biased;
                _ = shutdown.cancelled() => break,
                permit = Arc::clone(&semaphore).acquire_owned() => match permit {
                    Ok(permit) => permit,
                    Err(_) => break,
                },
            };

            let now = Utc::now();
            let lease_token = Uuid::new_v4();
            let leased_until = now + lease_duration;

            match self
                .repository
                .claim_next(now, lease_token, leased_until)
                .await
            {
                Ok(Some(claimed)) => {
                    let repository = Arc::clone(&self.repository);
                    let handlers = Arc::clone(&self.handlers);
                    let config = self.config;

                    let task_span = tracing::info_span!(
                        parent: None,
                        "background_task",
                        task_id = %claimed.id,
                        tenant_id = %claimed.tenant_id,
                        kind = %claimed.kind,
                        attempt = claimed.attempts,
                        max_attempts = claimed.max_attempts,
                    );

                    tokio::spawn(
                        async move {
                            let _permit = permit;

                            execute_claimed_task(repository, handlers, config, claimed).await;
                        }
                        .instrument(task_span),
                    );
                }
                Ok(None) => {
                    drop(permit);

                    wait_for_next_poll(
                        self.config.poll_interval,
                        self.wakeup.as_deref(),
                        &shutdown,
                    )
                    .await;
                }
                Err(error) => {
                    drop(permit);

                    tracing::warn!(%error, "failed to claim next background task");

                    wait_for_next_poll(self.config.poll_interval, None, &shutdown).await;
                }
            }
        }

        // Wait for all in-flight tasks to finish before returning.
        let _ = semaphore.acquire_many(concurrency as u32).await;
    }
}

async fn wait_for_next_poll(
    poll_interval: Duration,
    wakeup: Option<&Notify>,
    shutdown: &CancellationToken,
) {
    match wakeup {
        Some(notify) => {
            tokio::select! {
                biased;
                _ = shutdown.cancelled() => {}
                _ = notify.notified() => {}
                _ = tokio::time::sleep(poll_interval) => {}
            }
        }
        None => {
            tokio::select! {
                biased;
                _ = shutdown.cancelled() => {}
                _ = tokio::time::sleep(poll_interval) => {}
            }
        }
    }
}

async fn execute_claimed_task(
    repository: Arc<dyn TaskRepository>,
    handlers: Arc<HashMap<&'static str, Arc<dyn ErasedTaskHandler>>>,
    config: TaskWorkerConfig,
    claimed: ClaimedTask,
) {
    let task_id = claimed.id;
    let task_kind = claimed.kind.clone();
    let lease_token = claimed.lease_token;
    let attempts = claimed.attempts;
    let max_attempts = claimed.max_attempts;

    let Some(handler) = handlers.get(claimed.kind.as_str()).cloned() else {
        let message = format!("no handler registered for task kind '{task_kind}'");

        tracing::error!(%task_id, kind = %task_kind, "{message}");

        if let Err(error) = repository
            .finish(
                task_id,
                lease_token,
                TaskOutcome::Failed {
                    completed_at: Utc::now(),
                    error: message,
                },
            )
            .await
        {
            tracing::warn!(%task_id, %error, "failed to mark unhandled task as failed");
        }

        return;
    };

    let heartbeat_handle = spawn_heartbeat(
        Arc::clone(&repository),
        task_id,
        lease_token,
        config.heartbeat_interval,
        config.lease_duration,
    );

    let started = Instant::now();

    tracing::debug!("background task started");

    let outcome = handler.handle(&claimed).await;

    heartbeat_handle.abort();

    let transition = match outcome {
        Ok(()) => {
            tracing::info!(
                duration_ms = started.elapsed().as_millis() as u64,
                "background task completed"
            );

            TaskOutcome::Completed {
                completed_at: Utc::now(),
            }
        }
        Err(TaskError::Permanent(error)) => {
            tracing::warn!(%task_id, kind = %task_kind, %error, "background task failed permanently");

            TaskOutcome::Failed {
                completed_at: Utc::now(),
                error: error.to_string(),
            }
        }
        Err(TaskError::Retryable(error)) if attempts >= max_attempts => {
            tracing::warn!(
                %task_id,
                kind = %task_kind,
                attempts,
                max_attempts,
                %error,
                "background task exhausted retry attempts"
            );

            handler.on_exhausted(&claimed).await;

            TaskOutcome::Failed {
                completed_at: Utc::now(),
                error: error.to_string(),
            }
        }
        Err(TaskError::Retryable(error)) => {
            let delay = retry_backoff(config.retry_base_delay, config.retry_max_delay, attempts);
            let retry_at = Utc::now()
                + ChronoDuration::from_std(delay).unwrap_or_else(|_| ChronoDuration::seconds(5));

            tracing::warn!(
                %task_id,
                kind = %task_kind,
                attempts,
                max_attempts,
                delay_secs = delay.as_secs(),
                %error,
                "scheduling retry for background task"
            );

            TaskOutcome::Retry {
                available_at: retry_at,
                error: error.to_string(),
            }
        }
    };

    if let Err(error) = repository.finish(task_id, lease_token, transition).await {
        tracing::warn!(%task_id, kind = %task_kind, %error, "failed to persist task outcome");
    }
}

fn spawn_heartbeat(
    repository: Arc<dyn TaskRepository>,
    task_id: canopy_server_repositories::task::TaskId,
    lease_token: Uuid,
    heartbeat_interval: Duration,
    lease_duration: Duration,
) -> tokio::task::JoinHandle<()> {
    let lease_delta =
        ChronoDuration::from_std(lease_duration).unwrap_or_else(|_| ChronoDuration::seconds(60));

    tokio::spawn(
        async move {
            let mut interval =
                tokio::time::interval(heartbeat_interval.max(Duration::from_secs(1)));

            interval.tick().await;

            loop {
                interval.tick().await;

                match repository
                    .heartbeat(task_id, lease_token, Utc::now() + lease_delta)
                    .await
                {
                    Ok(true) => {}
                    Ok(false) => {
                        tracing::warn!(%task_id, "task lease lost during heartbeat");
                        break;
                    }
                    Err(error) => {
                        tracing::warn!(%task_id, %error, "task heartbeat failed");
                    }
                }
            }
        }
        .instrument(tracing::debug_span!("task_heartbeat")),
    )
}

fn retry_backoff(base: Duration, max: Duration, attempts: u32) -> Duration {
    ExponentialBuilder::default()
        .with_min_delay(base)
        .with_max_delay(max)
        .without_max_times()
        .with_jitter()
        .build()
        .nth(attempts.saturating_sub(1) as usize)
        .unwrap_or(max)
        .min(max)
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    use canopy_protocol::TenantId;
    use canopy_server_repositories::task::{ClaimedTask, MockTaskRepository, TaskId};
    use serde::{Deserialize, Serialize};
    use serde_json::json;

    use super::*;

    #[derive(Debug, Clone, Serialize, Deserialize)]
    struct EchoTask {
        value: String,
    }

    impl Task for EchoTask {
        const KIND: &'static str = "echo";
    }

    struct RecordingHandler {
        calls: Arc<AtomicUsize>,
        exhausted: Arc<AtomicUsize>,
        mode: HandlerMode,
    }

    enum HandlerMode {
        Ok,
        Retryable,
        Permanent,
    }

    #[async_trait]
    impl TaskHandler<EchoTask> for RecordingHandler {
        async fn handle(&self, _ctx: TaskContext, _task: EchoTask) -> Result<(), TaskError> {
            self.calls.fetch_add(1, Ordering::SeqCst);

            match self.mode {
                HandlerMode::Ok => Ok(()),
                HandlerMode::Retryable => Err(TaskError::Retryable(anyhow::anyhow!("transient"))),
                HandlerMode::Permanent => Err(TaskError::Permanent(anyhow::anyhow!("bad payload"))),
            }
        }

        async fn on_exhausted(&self, _ctx: TaskContext, _task: EchoTask) {
            self.exhausted.fetch_add(1, Ordering::SeqCst);
        }
    }

    fn claimed(attempts: u32, max_attempts: u32) -> ClaimedTask {
        ClaimedTask {
            id: TaskId::new(),
            tenant_id: TenantId::from(Uuid::from_u128(1)),
            kind: "echo".into(),
            ordering_key: None,
            payload: json!({ "value": "hi" }),
            attempts,
            max_attempts,
            lease_token: Uuid::new_v4(),
            created_at: Utc::now(),
        }
    }

    #[tokio::test]
    async fn completes_retries_and_fails_tasks_by_error_class_and_attempt_limit() {
        let shutdown = CancellationToken::new();
        let calls = Arc::new(AtomicUsize::new(0));
        let task = claimed(1, 3);
        let task_id = task.id;
        let lease = task.lease_token;

        let mut repo = MockTaskRepository::new();
        let mut first = Some(task);

        repo.expect_claim_next()
            .returning(move |_, _, _| Ok(first.take()));

        let shutdown_done = shutdown.clone();

        repo.expect_finish()
            .once()
            .withf(move |id, token, outcome| {
                *id == task_id
                    && *token == lease
                    && matches!(outcome, TaskOutcome::Completed { .. })
            })
            .returning(move |_, _, _| {
                shutdown_done.cancel();
                Ok(true)
            });

        let worker = TaskWorker::new(
            Arc::new(repo),
            TaskWorkerConfig {
                poll_interval: Duration::from_millis(10),
                ..Default::default()
            },
            None,
        )
        .with_handler(RecordingHandler {
            calls: Arc::clone(&calls),
            exhausted: Arc::new(AtomicUsize::new(0)),
            mode: HandlerMode::Ok,
        });

        worker.run(shutdown).await;

        assert_eq!(calls.load(Ordering::SeqCst), 1);

        // Retryable error under max_attempts schedules retry.
        let shutdown_retry = CancellationToken::new();
        let retry_task = claimed(1, 3);
        let retry_id = retry_task.id;
        let mut retry_first = Some(retry_task);

        let mut retry_repo = MockTaskRepository::new();

        retry_repo
            .expect_claim_next()
            .returning(move |_, _, _| Ok(retry_first.take()));

        let cancel_retry = shutdown_retry.clone();

        retry_repo
            .expect_finish()
            .once()
            .withf(move |id, _, outcome| {
                *id == retry_id && matches!(outcome, TaskOutcome::Retry { .. })
            })
            .returning(move |_, _, _| {
                cancel_retry.cancel();
                Ok(true)
            });

        let retry_exhausted = Arc::new(AtomicUsize::new(0));

        TaskWorker::new(
            Arc::new(retry_repo),
            TaskWorkerConfig {
                poll_interval: Duration::from_millis(10),
                ..Default::default()
            },
            None,
        )
        .with_handler(RecordingHandler {
            calls: Arc::new(AtomicUsize::new(0)),
            exhausted: Arc::clone(&retry_exhausted),
            mode: HandlerMode::Retryable,
        })
        .run(shutdown_retry)
        .await;

        assert_eq!(retry_exhausted.load(Ordering::SeqCst), 0);

        // Retryable error at max_attempts invokes on_exhausted and marks task failed.
        let shutdown_exhausted = CancellationToken::new();
        let exhausted_task = claimed(3, 3);
        let exhausted_id = exhausted_task.id;
        let mut exhausted_first = Some(exhausted_task);
        let exhausted_count = Arc::new(AtomicUsize::new(0));

        let mut exhausted_repo = MockTaskRepository::new();

        exhausted_repo
            .expect_claim_next()
            .returning(move |_, _, _| Ok(exhausted_first.take()));

        let cancel_exhausted = shutdown_exhausted.clone();

        exhausted_repo
            .expect_finish()
            .once()
            .withf(move |id, _, outcome| {
                *id == exhausted_id && matches!(outcome, TaskOutcome::Failed { .. })
            })
            .returning(move |_, _, _| {
                cancel_exhausted.cancel();
                Ok(true)
            });

        TaskWorker::new(
            Arc::new(exhausted_repo),
            TaskWorkerConfig {
                poll_interval: Duration::from_millis(10),
                ..Default::default()
            },
            None,
        )
        .with_handler(RecordingHandler {
            calls: Arc::new(AtomicUsize::new(0)),
            exhausted: Arc::clone(&exhausted_count),
            mode: HandlerMode::Retryable,
        })
        .run(shutdown_exhausted)
        .await;

        assert_eq!(exhausted_count.load(Ordering::SeqCst), 1);

        // Permanent error fails immediately even on attempt 1.
        let shutdown_perm = CancellationToken::new();
        let perm_task = claimed(1, 3);
        let perm_id = perm_task.id;
        let mut perm_first = Some(perm_task);

        let mut perm_repo = MockTaskRepository::new();

        perm_repo
            .expect_claim_next()
            .returning(move |_, _, _| Ok(perm_first.take()));

        let cancel_perm = shutdown_perm.clone();

        perm_repo
            .expect_finish()
            .once()
            .withf(move |id, _, outcome| {
                *id == perm_id && matches!(outcome, TaskOutcome::Failed { .. })
            })
            .returning(move |_, _, _| {
                cancel_perm.cancel();
                Ok(true)
            });

        TaskWorker::new(
            Arc::new(perm_repo),
            TaskWorkerConfig {
                poll_interval: Duration::from_millis(10),
                ..Default::default()
            },
            None,
        )
        .with_handler(RecordingHandler {
            calls: Arc::new(AtomicUsize::new(0)),
            exhausted: Arc::new(AtomicUsize::new(0)),
            mode: HandlerMode::Permanent,
        })
        .run(shutdown_perm)
        .await;
    }

    #[test]
    fn retry_backoff_scales_with_jitter_and_caps_at_max() {
        let base = Duration::from_secs(2);
        let max = Duration::from_secs(20);

        for attempt in 1..=8 {
            let delay = retry_backoff(base, max, attempt);

            assert!(delay <= max, "attempt {attempt}: {delay:?} > {max:?}");
        }
    }

    #[tokio::test]
    async fn fails_permanently_on_unknown_kind_or_malformed_payload() {
        let shutdown = CancellationToken::new();

        let mut unknown_task = claimed(1, 3);
        unknown_task.kind = "does_not_exist".into();

        let unknown_id = unknown_task.id;
        let mut first = Some(unknown_task);

        let mut repo = MockTaskRepository::new();

        repo.expect_claim_next()
            .returning(move |_, _, _| Ok(first.take()));

        let cancel = shutdown.clone();

        repo.expect_finish()
            .once()
            .withf(move |id, _, outcome| {
                *id == unknown_id
                    && matches!(outcome, TaskOutcome::Failed { error, .. } if error.contains("does_not_exist"))
            })
            .returning(move |_, _, _| {
                cancel.cancel();
                Ok(true)
            });

        TaskWorker::new(
            Arc::new(repo),
            TaskWorkerConfig {
                poll_interval: Duration::from_millis(10),
                ..Default::default()
            },
            None,
        )
        .run(shutdown)
        .await;

        let shutdown_bad = CancellationToken::new();

        let mut bad_payload_task = claimed(1, 3);
        bad_payload_task.payload = json!({ "wrong_field": 123 });

        let bad_id = bad_payload_task.id;
        let mut second = Some(bad_payload_task);

        let calls = Arc::new(AtomicUsize::new(0));
        let mut bad_repo = MockTaskRepository::new();

        bad_repo
            .expect_claim_next()
            .returning(move |_, _, _| Ok(second.take()));

        let cancel_bad = shutdown_bad.clone();

        bad_repo
            .expect_finish()
            .once()
            .withf(move |id, _, outcome| {
                *id == bad_id && matches!(outcome, TaskOutcome::Failed { .. })
            })
            .returning(move |_, _, _| {
                cancel_bad.cancel();
                Ok(true)
            });

        TaskWorker::new(
            Arc::new(bad_repo),
            TaskWorkerConfig {
                poll_interval: Duration::from_millis(10),
                ..Default::default()
            },
            None,
        )
        .with_handler(RecordingHandler {
            calls: Arc::clone(&calls),
            exhausted: Arc::new(AtomicUsize::new(0)),
            mode: HandlerMode::Ok,
        })
        .run(shutdown_bad)
        .await;

        assert_eq!(calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn wakeup_notify_claims_task_without_waiting_for_poll_interval() {
        let shutdown = CancellationToken::new();
        let wakeup = Arc::new(Notify::new());
        let task = claimed(1, 3);
        let task_id = task.id;

        let claim_count = Arc::new(AtomicUsize::new(0));
        let claim_count_clone = Arc::clone(&claim_count);
        let mut pending = Some(task);
        let first_empty = Arc::new(Notify::new());
        let first_empty_clone = Arc::clone(&first_empty);

        let mut repo = MockTaskRepository::new();

        repo.expect_claim_next().returning(move |_, _, _| {
            let attempt = claim_count_clone.fetch_add(1, Ordering::SeqCst);

            if attempt == 0 {
                first_empty_clone.notify_one();
                Ok(None)
            } else {
                Ok(pending.take())
            }
        });

        let cancel = shutdown.clone();

        repo.expect_finish()
            .once()
            .withf(move |id, _, outcome| {
                *id == task_id && matches!(outcome, TaskOutcome::Completed { .. })
            })
            .returning(move |_, _, _| {
                cancel.cancel();
                Ok(true)
            });

        let calls = Arc::new(AtomicUsize::new(0));

        let worker = TaskWorker::new(
            Arc::new(repo),
            TaskWorkerConfig {
                poll_interval: Duration::from_secs(60),
                ..Default::default()
            },
            Some(Arc::clone(&wakeup)),
        )
        .with_handler(RecordingHandler {
            calls: Arc::clone(&calls),
            exhausted: Arc::new(AtomicUsize::new(0)),
            mode: HandlerMode::Ok,
        });

        let handle = tokio::spawn(worker.run(shutdown));

        first_empty.notified().await;
        tokio::task::yield_now().await;
        wakeup.notify_one();

        tokio::time::timeout(Duration::from_secs(2), handle)
            .await
            .expect("worker should wake immediately on notify")
            .unwrap();

        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn shutdown_waits_for_in_flight_task_to_finish_before_returning() {
        let shutdown = CancellationToken::new();
        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let finished = Arc::new(AtomicUsize::new(0));

        struct BlockingHandler {
            started: Arc<Notify>,
            release: Arc<Notify>,
        }

        #[async_trait]
        impl TaskHandler<EchoTask> for BlockingHandler {
            async fn handle(&self, _ctx: TaskContext, _task: EchoTask) -> Result<(), TaskError> {
                self.started.notify_one();
                self.release.notified().await;

                Ok(())
            }
        }

        let task = claimed(1, 3);
        let task_id = task.id;
        let mut first = Some(task);

        let mut repo = MockTaskRepository::new();

        repo.expect_claim_next()
            .returning(move |_, _, _| Ok(first.take()));

        let finished_clone = Arc::clone(&finished);

        repo.expect_finish()
            .once()
            .withf(move |id, _, outcome| {
                *id == task_id && matches!(outcome, TaskOutcome::Completed { .. })
            })
            .returning(move |_, _, _| {
                finished_clone.fetch_add(1, Ordering::SeqCst);
                Ok(true)
            });

        let worker = TaskWorker::new(
            Arc::new(repo),
            TaskWorkerConfig {
                poll_interval: Duration::from_millis(10),
                ..Default::default()
            },
            None,
        )
        .with_handler(BlockingHandler {
            started: Arc::clone(&started),
            release: Arc::clone(&release),
        });

        let handle = tokio::spawn(worker.run(shutdown.clone()));

        started.notified().await;
        shutdown.cancel();
        tokio::task::yield_now().await;

        assert_eq!(finished.load(Ordering::SeqCst), 0);

        release.notify_one();

        tokio::time::timeout(Duration::from_secs(2), handle)
            .await
            .expect("worker should drain after in-flight task finishes")
            .unwrap();

        assert_eq!(finished.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn enforces_max_concurrency_limit_across_claimed_tasks() {
        let shutdown = CancellationToken::new();
        let active = Arc::new(AtomicUsize::new(0));
        let max_seen = Arc::new(AtomicUsize::new(0));
        let two_active = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());

        struct ConcurrencyHandler {
            active: Arc<AtomicUsize>,
            max_seen: Arc<AtomicUsize>,
            two_active: Arc<Notify>,
            release: Arc<Notify>,
        }

        #[async_trait]
        impl TaskHandler<EchoTask> for ConcurrencyHandler {
            async fn handle(&self, _ctx: TaskContext, _task: EchoTask) -> Result<(), TaskError> {
                let current = self.active.fetch_add(1, Ordering::SeqCst) + 1;
                self.max_seen.fetch_max(current, Ordering::SeqCst);

                if current == 2 {
                    self.two_active.notify_one();
                }

                self.release.notified().await;
                self.active.fetch_sub(1, Ordering::SeqCst);

                Ok(())
            }
        }

        let mut queue =
            std::collections::VecDeque::from([claimed(1, 3), claimed(1, 3), claimed(1, 3)]);
        let completed = Arc::new(AtomicUsize::new(0));

        let mut repo = MockTaskRepository::new();

        repo.expect_claim_next()
            .returning(move |_, _, _| Ok(queue.pop_front()));

        let completed_clone = Arc::clone(&completed);
        let cancel = shutdown.clone();

        repo.expect_finish().times(3).returning(move |_, _, _| {
            if completed_clone.fetch_add(1, Ordering::SeqCst) + 1 == 3 {
                cancel.cancel();
            }

            Ok(true)
        });

        let worker = TaskWorker::new(
            Arc::new(repo),
            TaskWorkerConfig {
                poll_interval: Duration::from_millis(10),
                concurrency: 2,
                ..Default::default()
            },
            None,
        )
        .with_handler(ConcurrencyHandler {
            active: Arc::clone(&active),
            max_seen: Arc::clone(&max_seen),
            two_active: Arc::clone(&two_active),
            release: Arc::clone(&release),
        });

        let handle = tokio::spawn(worker.run(shutdown));

        two_active.notified().await;
        tokio::time::sleep(Duration::from_millis(30)).await;

        assert_eq!(active.load(Ordering::SeqCst), 2);
        assert_eq!(max_seen.load(Ordering::SeqCst), 2);

        release.notify_waiters();
        tokio::time::sleep(Duration::from_millis(20)).await;
        release.notify_waiters();

        tokio::time::timeout(Duration::from_secs(2), handle)
            .await
            .expect("worker should finish all 3 tasks")
            .unwrap();

        assert_eq!(completed.load(Ordering::SeqCst), 3);
        assert_eq!(max_seen.load(Ordering::SeqCst), 2);
    }
}

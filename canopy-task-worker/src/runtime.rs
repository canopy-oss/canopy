use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use canopy_server_repositories::task::TaskRepository;
use canopy_services::tasks::{Task, TaskRegistry};
use tokio::{sync::Notify, task::JoinSet};
use tokio_util::sync::CancellationToken;
use tracing::Instrument;

use crate::{ScheduledTask, TaskHandler, TaskWorker, TaskWorkerConfig};

/// Builder for assembling a [`WorkerRuntime`] with a task queue and periodic [`ScheduledTask`]s.
#[derive(Default)]
pub struct WorkerRuntimeBuilder {
    task_worker: Option<TaskWorker>,
    scheduled: Vec<Arc<dyn ScheduledTask>>,
}

impl WorkerRuntimeBuilder {
    /// Configures the durable task queue worker backed by `repository`.
    pub fn with_task_queue(
        mut self,
        repository: Arc<dyn TaskRepository>,
        config: TaskWorkerConfig,
        wakeup: Option<Arc<Notify>>,
    ) -> Self {
        self.task_worker = Some(TaskWorker::new(repository, config, wakeup));
        self
    }

    /// Registers a typed [`TaskHandler`] on the configured task queue worker.
    ///
    /// # Panics
    ///
    /// Panics if [`Self::with_task_queue`] has not been called first.
    pub fn register_task<T: Task, H: TaskHandler<T>>(mut self, handler: H) -> Self {
        let worker = self
            .task_worker
            .take()
            .expect("with_task_queue must be called before register_task");

        self.task_worker = Some(worker.with_handler(handler));
        self
    }

    /// Registers a periodic [`ScheduledTask`] executed on its configured interval until shutdown.
    pub fn register_scheduled<S: ScheduledTask>(mut self, task: S) -> Self {
        self.scheduled.push(Arc::new(task));
        self
    }

    pub fn build(self) -> WorkerRuntime {
        WorkerRuntime {
            task_worker: self.task_worker,
            scheduled: self.scheduled,
        }
    }
}

impl TaskRegistry for WorkerRuntimeBuilder {
    fn register_task<T: Task, H: TaskHandler<T>>(self, handler: H) -> Self {
        Self::register_task(self, handler)
    }

    fn register_scheduled<S: ScheduledTask>(self, task: S) -> Self {
        Self::register_scheduled(self, task)
    }
}

/// Unified background runtime running the task queue worker and periodic [`ScheduledTask`]s.
pub struct WorkerRuntime {
    task_worker: Option<TaskWorker>,
    scheduled: Vec<Arc<dyn ScheduledTask>>,
}

impl WorkerRuntime {
    pub fn builder() -> WorkerRuntimeBuilder {
        WorkerRuntimeBuilder::default()
    }

    /// Runs the task queue worker and all scheduled tasks until `shutdown` is cancelled.
    pub async fn run(self, shutdown: CancellationToken) {
        let mut tasks = JoinSet::new();

        if let Some(worker) = self.task_worker {
            let token = shutdown.clone();

            tasks.spawn(async move {
                worker.run(token).await;
            });
        }

        for scheduled in self.scheduled {
            let token = shutdown.clone();

            tasks.spawn(async move {
                run_scheduled_task(scheduled, token).await;
            });
        }

        while let Some(result) = tasks.join_next().await {
            if let Err(error) = result {
                tracing::error!(%error, "worker runtime task panicked");
            }
        }
    }

    /// Spawns the runtime onto the current Tokio runtime.
    pub fn spawn(self, shutdown: CancellationToken) -> tokio::task::JoinHandle<()> {
        tokio::spawn(
            self.run(shutdown)
                .instrument(tracing::info_span!(parent: None, "worker_runtime")),
        )
    }
}

async fn run_scheduled_task(task: Arc<dyn ScheduledTask>, shutdown: CancellationToken) {
    let mut interval = tokio::time::interval(task.interval().max(Duration::from_millis(50)));

    // Skip the immediate first tick so startup is not delayed by sweeps.
    interval.tick().await;

    loop {
        tokio::select! {
            biased;
            _ = shutdown.cancelled() => break,
            _ = interval.tick() => {
                let tick_span = tracing::debug_span!(
                    parent: None,
                    "scheduled_task",
                    task = task.name(),
                );

                async {
                    let started = Instant::now();

                    match task.run().await {
                        Ok(()) => {
                            tracing::debug!(
                                duration_ms = started.elapsed().as_millis() as u64,
                                "scheduled worker task completed"
                            );
                        }
                        Err(error) => {
                            tracing::warn!(task = task.name(), %error, "scheduled worker task failed");
                        }
                    }
                }
                .instrument(tick_span)
                .await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    use async_trait::async_trait;

    use super::*;

    struct CountingTask {
        ticks: Arc<AtomicUsize>,
        shutdown: CancellationToken,
    }

    #[async_trait]
    impl ScheduledTask for CountingTask {
        fn name(&self) -> &'static str {
            "counting"
        }

        fn interval(&self) -> Duration {
            Duration::from_millis(50)
        }

        async fn run(&self) -> anyhow::Result<()> {
            if self.ticks.fetch_add(1, Ordering::SeqCst) + 1 >= 2 {
                self.shutdown.cancel();
            }

            Ok(())
        }
    }

    #[tokio::test]
    async fn scheduled_tasks_run_periodically_and_stop_on_shutdown() {
        let ticks = Arc::new(AtomicUsize::new(0));
        let shutdown = CancellationToken::new();

        let runtime = WorkerRuntime::builder()
            .register_scheduled(CountingTask {
                ticks: Arc::clone(&ticks),
                shutdown: shutdown.clone(),
            })
            .build();

        runtime.run(shutdown).await;

        assert!(ticks.load(Ordering::SeqCst) >= 2);
    }

    #[tokio::test]
    async fn scheduled_task_continues_running_after_returning_an_error() {
        let ticks = Arc::new(AtomicUsize::new(0));
        let shutdown = CancellationToken::new();

        struct FlakyTask {
            ticks: Arc<AtomicUsize>,
            shutdown: CancellationToken,
        }

        #[async_trait]
        impl ScheduledTask for FlakyTask {
            fn name(&self) -> &'static str {
                "flaky"
            }

            fn interval(&self) -> Duration {
                Duration::from_millis(50)
            }

            async fn run(&self) -> anyhow::Result<()> {
                let count = self.ticks.fetch_add(1, Ordering::SeqCst) + 1;

                if count == 1 {
                    anyhow::bail!("transient failure");
                }

                self.shutdown.cancel();

                Ok(())
            }
        }

        let runtime = WorkerRuntime::builder()
            .register_scheduled(FlakyTask {
                ticks: Arc::clone(&ticks),
                shutdown: shutdown.clone(),
            })
            .build();

        runtime.run(shutdown).await;

        assert_eq!(ticks.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn runs_task_queue_and_scheduled_tasks_together_until_shutdown() {
        use canopy_protocol::TenantId;
        use canopy_server_repositories::task::{
            ClaimedTask, MockTaskRepository, TaskId, TaskOutcome,
        };
        use chrono::Utc;
        use serde::{Deserialize, Serialize};
        use serde_json::json;
        use uuid::Uuid;

        use crate::{TaskContext, TaskError};

        #[derive(Debug, Serialize, Deserialize)]
        struct PingTask;

        impl Task for PingTask {
            const KIND: &'static str = "ping";
        }

        struct PingHandler {
            ran: Arc<AtomicUsize>,
        }

        #[async_trait]
        impl TaskHandler<PingTask> for PingHandler {
            async fn handle(&self, _ctx: TaskContext, _task: PingTask) -> Result<(), TaskError> {
                self.ran.fetch_add(1, Ordering::SeqCst);

                Ok(())
            }
        }

        struct OnceScheduled {
            ran: Arc<AtomicUsize>,
            shutdown: CancellationToken,
            task_ran: Arc<AtomicUsize>,
        }

        #[async_trait]
        impl ScheduledTask for OnceScheduled {
            fn name(&self) -> &'static str {
                "once"
            }

            fn interval(&self) -> Duration {
                Duration::from_millis(50)
            }

            async fn run(&self) -> anyhow::Result<()> {
                self.ran.fetch_add(1, Ordering::SeqCst);

                if self.task_ran.load(Ordering::SeqCst) >= 1 {
                    self.shutdown.cancel();
                }

                Ok(())
            }
        }

        let shutdown = CancellationToken::new();
        let task_ran = Arc::new(AtomicUsize::new(0));
        let scheduled_ran = Arc::new(AtomicUsize::new(0));

        let task = ClaimedTask {
            id: TaskId::new(),
            tenant_id: TenantId::from(Uuid::from_u128(1)),
            kind: "ping".into(),
            ordering_key: None,
            payload: json!(null),
            attempts: 1,
            max_attempts: 3,
            lease_token: Uuid::new_v4(),
            created_at: Utc::now(),
        };

        let task_id = task.id;
        let mut pending = Some(task);

        let mut repo = MockTaskRepository::new();

        repo.expect_claim_next()
            .returning(move |_, _, _| Ok(pending.take()));

        repo.expect_finish()
            .once()
            .withf(move |id, _, outcome| {
                *id == task_id && matches!(outcome, TaskOutcome::Completed { .. })
            })
            .returning(|_, _, _| Ok(true));

        let runtime = WorkerRuntime::builder()
            .with_task_queue(
                Arc::new(repo),
                TaskWorkerConfig {
                    poll_interval: Duration::from_millis(10),
                    ..Default::default()
                },
                None,
            )
            .register_task(PingHandler {
                ran: Arc::clone(&task_ran),
            })
            .register_scheduled(OnceScheduled {
                ran: Arc::clone(&scheduled_ran),
                shutdown: shutdown.clone(),
                task_ran: Arc::clone(&task_ran),
            })
            .build();

        tokio::time::timeout(Duration::from_secs(2), runtime.run(shutdown))
            .await
            .expect("runtime should execute both task queue and scheduled task");

        assert_eq!(task_ran.load(Ordering::SeqCst), 1);
        assert!(scheduled_ran.load(Ordering::SeqCst) >= 1);
    }

    #[tokio::test]
    async fn spawn_runs_in_background_and_stops_on_cancel() {
        let ticks = Arc::new(AtomicUsize::new(0));
        let shutdown = CancellationToken::new();

        let handle = WorkerRuntime::builder()
            .register_scheduled(CountingTask {
                ticks: Arc::clone(&ticks),
                shutdown: shutdown.clone(),
            })
            .build()
            .spawn(shutdown);

        tokio::time::timeout(Duration::from_secs(2), handle)
            .await
            .expect("spawned runtime should finish cleanly")
            .unwrap();

        assert!(ticks.load(Ordering::SeqCst) >= 2);
    }

    #[tokio::test]
    async fn empty_runtime_returns_immediately() {
        let shutdown = CancellationToken::new();

        tokio::time::timeout(
            Duration::from_millis(200),
            WorkerRuntime::builder().build().run(shutdown),
        )
        .await
        .expect("empty runtime should exit immediately");
    }

    #[test]
    #[should_panic(expected = "with_task_queue must be called before register_task")]
    fn register_task_without_task_queue_panics() {
        use serde::{Deserialize, Serialize};

        use crate::{TaskContext, TaskError};

        #[derive(Serialize, Deserialize)]
        struct DummyTask;

        impl Task for DummyTask {
            const KIND: &'static str = "dummy";
        }

        struct DummyHandler;

        #[async_trait]
        impl TaskHandler<DummyTask> for DummyHandler {
            async fn handle(&self, _ctx: TaskContext, _task: DummyTask) -> Result<(), TaskError> {
                Ok(())
            }
        }

        let _ = WorkerRuntime::builder().register_task(DummyHandler);
    }
}

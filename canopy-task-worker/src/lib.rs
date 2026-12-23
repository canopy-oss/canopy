//! Generic durable task queue worker and scheduled job runner.

use std::time::Duration;

pub use canopy_services::tasks::{ScheduledTask, Task, TaskContext, TaskError, TaskHandler};

mod runtime;
mod worker;

pub use runtime::{WorkerRuntime, WorkerRuntimeBuilder};
pub use worker::TaskWorker;

const DEFAULT_POLL_INTERVAL: Duration = Duration::from_millis(250);
const DEFAULT_CONCURRENCY: usize = 16;
const DEFAULT_LEASE_DURATION: Duration = Duration::from_secs(60);
const DEFAULT_HEARTBEAT_INTERVAL: Duration = Duration::from_secs(20);
const DEFAULT_RETRY_BASE_DELAY: Duration = Duration::from_secs(2);
const DEFAULT_RETRY_MAX_DELAY: Duration = Duration::from_secs(300);

/// Execution, polling, leasing, and retry backoff settings for [`TaskWorker`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TaskWorkerConfig {
    #[serde(with = "humantime_serde")]
    pub poll_interval: Duration,
    pub concurrency: usize,
    #[serde(with = "humantime_serde")]
    pub lease_duration: Duration,
    #[serde(with = "humantime_serde")]
    pub heartbeat_interval: Duration,
    #[serde(with = "humantime_serde")]
    pub retry_base_delay: Duration,
    #[serde(with = "humantime_serde")]
    pub retry_max_delay: Duration,
}

impl Default for TaskWorkerConfig {
    fn default() -> Self {
        Self {
            poll_interval: DEFAULT_POLL_INTERVAL,
            concurrency: DEFAULT_CONCURRENCY,
            lease_duration: DEFAULT_LEASE_DURATION,
            heartbeat_interval: DEFAULT_HEARTBEAT_INTERVAL,
            retry_base_delay: DEFAULT_RETRY_BASE_DELAY,
            retry_max_delay: DEFAULT_RETRY_MAX_DELAY,
        }
    }
}

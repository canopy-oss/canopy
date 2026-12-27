use std::{
    sync::Arc,
    time::{Duration, SystemTime},
};

use async_trait::async_trait;
use canopy_server_repositories::{
    oauth::PendingOAuthAuthorizationRepository, pending_login::PendingLoginRepository,
};
use chrono::Utc;
use serde::{Deserialize, Serialize};

use crate::tasks::ScheduledTask;

use super::{SessionService, oauth::Storage};

const DEFAULT_SWEEP_INTERVAL: Duration = Duration::from_secs(60);

/// Schedule settings for [`SweepSessions`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SweepSessionsConfig {
    #[serde(with = "humantime_serde")]
    pub interval: Duration,
}

impl Default for SweepSessionsConfig {
    fn default() -> Self {
        Self {
            interval: DEFAULT_SWEEP_INTERVAL,
        }
    }
}

/// Periodically deletes expired browser sessions.
pub struct SweepSessions {
    sessions: Arc<SessionService>,
    config: SweepSessionsConfig,
}

impl SweepSessions {
    pub fn new(sessions: Arc<SessionService>, config: SweepSessionsConfig) -> Self {
        Self { sessions, config }
    }
}

#[async_trait]
impl ScheduledTask for SweepSessions {
    fn name(&self) -> &'static str {
        "sweep_sessions"
    }

    fn interval(&self) -> Duration {
        self.config.interval
    }

    async fn run(&self) -> anyhow::Result<()> {
        self.sessions.sweep_expired().await?;

        Ok(())
    }
}

/// Schedule settings for [`SweepOAuthStorage`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SweepOAuthStorageConfig {
    #[serde(with = "humantime_serde")]
    pub interval: Duration,
}

impl Default for SweepOAuthStorageConfig {
    fn default() -> Self {
        Self {
            interval: DEFAULT_SWEEP_INTERVAL,
        }
    }
}

/// Periodically sweeps expired OAuth authorization server storage entries.
pub struct SweepOAuthStorage<O: Storage + Send + Sync + 'static> {
    store: Arc<O>,
    config: SweepOAuthStorageConfig,
}

impl<O: Storage + Send + Sync + 'static> SweepOAuthStorage<O> {
    pub fn new(store: Arc<O>, config: SweepOAuthStorageConfig) -> Self {
        Self { store, config }
    }
}

#[async_trait]
impl<O: Storage + Send + Sync + 'static> ScheduledTask for SweepOAuthStorage<O> {
    fn name(&self) -> &'static str {
        "sweep_oauth_storage"
    }

    fn interval(&self) -> Duration {
        self.config.interval
    }

    async fn run(&self) -> anyhow::Result<()> {
        self.store.sweep_expired(SystemTime::now()).await?;

        Ok(())
    }
}

/// Schedule settings for [`SweepPendingOAuth`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SweepPendingOAuthConfig {
    #[serde(with = "humantime_serde")]
    pub interval: Duration,
}

impl Default for SweepPendingOAuthConfig {
    fn default() -> Self {
        Self {
            interval: DEFAULT_SWEEP_INTERVAL,
        }
    }
}

/// Periodically deletes expired pending OAuth authorization requests.
pub struct SweepPendingOAuth {
    repository: Arc<dyn PendingOAuthAuthorizationRepository>,
    config: SweepPendingOAuthConfig,
}

impl SweepPendingOAuth {
    pub fn new(
        repository: Arc<dyn PendingOAuthAuthorizationRepository>,
        config: SweepPendingOAuthConfig,
    ) -> Self {
        Self { repository, config }
    }
}

#[async_trait]
impl ScheduledTask for SweepPendingOAuth {
    fn name(&self) -> &'static str {
        "sweep_pending_oauth"
    }

    fn interval(&self) -> Duration {
        self.config.interval
    }

    async fn run(&self) -> anyhow::Result<()> {
        let deleted = self
            .repository
            .delete_expired_pending_authorizations(Utc::now())
            .await?;

        if deleted > 0 {
            tracing::info!(deleted, "swept expired pending OAuth authorizations");
        } else {
            tracing::debug!(deleted, "swept expired pending OAuth authorizations");
        }

        Ok(())
    }
}

/// Schedule settings for [`SweepPendingLogins`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SweepPendingLoginsConfig {
    #[serde(with = "humantime_serde")]
    pub interval: Duration,
}

impl Default for SweepPendingLoginsConfig {
    fn default() -> Self {
        Self {
            interval: DEFAULT_SWEEP_INTERVAL,
        }
    }
}

/// Periodically deletes expired pending OIDC login transactions.
pub struct SweepPendingLogins {
    repository: Arc<dyn PendingLoginRepository>,
    config: SweepPendingLoginsConfig,
}

impl SweepPendingLogins {
    pub fn new(
        repository: Arc<dyn PendingLoginRepository>,
        config: SweepPendingLoginsConfig,
    ) -> Self {
        Self { repository, config }
    }
}

#[async_trait]
impl ScheduledTask for SweepPendingLogins {
    fn name(&self) -> &'static str {
        "sweep_pending_logins"
    }

    fn interval(&self) -> Duration {
        self.config.interval
    }

    async fn run(&self) -> anyhow::Result<()> {
        let deleted = self.repository.delete_expired(Utc::now()).await?;

        if deleted > 0 {
            tracing::info!(deleted, "swept expired pending logins");
        } else {
            tracing::debug!(deleted, "swept expired pending logins");
        }

        Ok(())
    }
}

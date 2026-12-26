use serde::{Deserialize, Serialize};

use crate::{
    authn::tasks::{
        SweepOAuthStorageConfig, SweepPendingLoginsConfig, SweepPendingOAuthConfig,
        SweepSessionsConfig,
    },
    idempotency::tasks::SweepIdempotencyKeysConfig,
    plugins::SweepPluginBlobsConfig,
    tasks::SweepTerminalTasksConfig,
};

/// Configuration for all periodic sweeper tasks.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WorkerSweeps {
    pub idempotency_keys: SweepIdempotencyKeysConfig,
    pub terminal_tasks: SweepTerminalTasksConfig,
    pub sessions: SweepSessionsConfig,
    pub oauth_storage: SweepOAuthStorageConfig,
    pub pending_oauth: SweepPendingOAuthConfig,
    pub pending_logins: SweepPendingLoginsConfig,
    pub plugin_blobs: SweepPluginBlobsConfig,
}

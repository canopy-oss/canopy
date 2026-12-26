mod m20261212_000001_initial;
mod m20261213_000002_oauth;
mod m20261215_000003_sessions;
mod m20261216_000004_service_accounts_and_api_tokens;
mod m20261216_000005_agents;
mod m20261216_000006_acp_sessions;
mod m20261219_000007_webhooks;
mod m20261222_000008_rpc_idempotency_keys;
mod m20261222_000009_tasks;
mod m20261222_000010_drop_user_avatar_url;
mod m20261223_000011_oauth_pending_requested_tenant;
mod m20261223_000012_decoupled_oauth_broker;
mod m20261223_000013_live_objects;
mod m20261224_000014_installed_plugins;
mod m20261224_000015_plugin_blobs;
mod m20261224_000016_drop_plugin_instance_version;
mod m20261224_000017_default_plugins;
mod m20261224_000018_passkeys;

use anyhow::{Result, ensure};
use sea_orm::DatabaseConnection;
use sea_orm_migration::prelude::*;

struct Migrator;

impl MigratorTrait for Migrator {
    fn migrations() -> Vec<Box<dyn MigrationTrait>> {
        vec![
            Box::new(m20261212_000001_initial::Migration),
            Box::new(m20261213_000002_oauth::Migration),
            Box::new(m20261215_000003_sessions::Migration),
            Box::new(m20261216_000004_service_accounts_and_api_tokens::Migration),
            Box::new(m20261216_000005_agents::Migration),
            Box::new(m20261216_000006_acp_sessions::Migration),
            Box::new(m20261219_000007_webhooks::Migration),
            Box::new(m20261222_000008_rpc_idempotency_keys::Migration),
            Box::new(m20261222_000009_tasks::Migration),
            Box::new(m20261222_000010_drop_user_avatar_url::Migration),
            Box::new(m20261223_000011_oauth_pending_requested_tenant::Migration),
            Box::new(m20261223_000012_decoupled_oauth_broker::Migration),
            Box::new(m20261223_000013_live_objects::Migration),
            Box::new(m20261224_000014_installed_plugins::Migration),
            Box::new(m20261224_000015_plugin_blobs::Migration),
            Box::new(m20261224_000016_drop_plugin_instance_version::Migration),
            Box::new(m20261224_000017_default_plugins::Migration),
            Box::new(m20261224_000018_passkeys::Migration),
        ]
    }
}

/// Applies pending migrations and checks applied migration versions.
pub async fn migrate(db: &DatabaseConnection) -> Result<()> {
    Migrator::up(db, None).await?;

    Ok(())
}

/// Checks migration history without creating or changing tables.
pub async fn validate(db: &DatabaseConnection) -> Result<()> {
    let pending = Migrator::get_pending_migrations_read_only(db).await?;

    ensure!(
        pending.is_empty(),
        "database migrations pending; run canopy-migrate-seaorm"
    );

    Ok(())
}

#[cfg(test)]
mod tests;

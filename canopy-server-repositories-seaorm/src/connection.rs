use std::{str::FromStr, time::Duration};

use anyhow::{Result, ensure};
use sea_orm::{
    ConnectOptions, Database, DatabaseConnection, DatabaseTransaction, DbBackend, DbErr,
    IsolationLevel, TransactionTrait, sqlx::sqlite::SqliteConnectOptions,
};

/// Opens the database without running migrations.
pub async fn connect(url: &str) -> Result<DatabaseConnection> {
    let sqlite = url.starts_with("sqlite:");

    ensure!(
        sqlite || url.starts_with("postgres://") || url.starts_with("postgresql://"),
        "database URL must use sqlite:, postgres://, or postgresql://"
    );

    let mut options = ConnectOptions::new(url);

    options
        .max_connections(if sqlite { 1 } else { 10 })
        .min_connections(1)
        .max_lifetime(None)
        .idle_timeout(None)
        .acquire_timeout(Duration::from_secs(10));

    if sqlite {
        let path = SqliteConnectOptions::from_str(url)?;

        let mode = url.split_once('?').and_then(|(_, query)| {
            query
                .split('&')
                .find_map(|param| param.strip_prefix("mode="))
        });

        if mode.is_none()
            && !url.contains(":memory:")
            && let Some(parent) = path.get_filename().parent()
            && !parent.as_os_str().is_empty()
        {
            tokio::fs::create_dir_all(parent).await?;
        }

        let create = mode.is_none();

        options.map_sqlx_sqlite_opts(move |opts| {
            let opts = opts.foreign_keys(true).busy_timeout(Duration::from_secs(5));

            if create {
                opts.create_if_missing(true)
            } else {
                opts
            }
        });
    }

    Ok(Database::connect(options).await?)
}

pub(crate) async fn begin_transaction(
    db: &DatabaseConnection,
) -> Result<DatabaseTransaction, DbErr> {
    let isolation = (db.get_database_backend() == DbBackend::Postgres)
        .then_some(IsolationLevel::RepeatableRead);

    db.begin_with_config(isolation, None).await
}

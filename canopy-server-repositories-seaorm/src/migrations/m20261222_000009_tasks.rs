use sea_orm::DbBackend;
use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();

        match manager.get_database_backend() {
            DbBackend::Postgres => {
                db.execute_unprepared(
                    "CREATE TABLE tasks (
                        id UUID PRIMARY KEY,
                        tenant_id UUID NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
                        kind TEXT NOT NULL,
                        ordering_key TEXT NULL,
                        dedupe_key TEXT NULL,
                        payload TEXT NOT NULL,
                        status TEXT NOT NULL,
                        attempts INTEGER NOT NULL DEFAULT 0,
                        max_attempts INTEGER NOT NULL,
                        available_at TIMESTAMPTZ NOT NULL,
                        lease_token UUID NULL,
                        leased_until TIMESTAMPTZ NULL,
                        last_error TEXT NULL,
                        created_at TIMESTAMPTZ NOT NULL,
                        completed_at TIMESTAMPTZ NULL
                    );
                    CREATE UNIQUE INDEX tasks_active_ordering_key
                        ON tasks (ordering_key)
                        WHERE status = 'processing' AND ordering_key IS NOT NULL;
                    CREATE UNIQUE INDEX tasks_dedupe_key
                        ON tasks (tenant_id, dedupe_key)
                        WHERE dedupe_key IS NOT NULL;
                    CREATE INDEX tasks_claim_idx
                        ON tasks (status, available_at, created_at, id);
                    CREATE INDEX tasks_ordering_fifo_idx
                        ON tasks (ordering_key, status, created_at, id)
                        WHERE ordering_key IS NOT NULL;
                    CREATE INDEX tasks_completed_at_idx
                        ON tasks (completed_at)
                        WHERE completed_at IS NOT NULL;",
                )
                .await?;
            }
            _ => {
                db.execute_unprepared(
                    "CREATE TABLE tasks (
                        id BLOB PRIMARY KEY,
                        tenant_id BLOB NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
                        kind TEXT NOT NULL,
                        ordering_key TEXT NULL,
                        dedupe_key TEXT NULL,
                        payload TEXT NOT NULL,
                        status TEXT NOT NULL,
                        attempts INTEGER NOT NULL DEFAULT 0,
                        max_attempts INTEGER NOT NULL,
                        available_at TEXT NOT NULL,
                        lease_token BLOB NULL,
                        leased_until TEXT NULL,
                        last_error TEXT NULL,
                        created_at TEXT NOT NULL,
                        completed_at TEXT NULL
                    );
                    CREATE UNIQUE INDEX tasks_active_ordering_key
                        ON tasks (ordering_key)
                        WHERE status = 'processing' AND ordering_key IS NOT NULL;
                    CREATE UNIQUE INDEX tasks_dedupe_key
                        ON tasks (tenant_id, dedupe_key)
                        WHERE dedupe_key IS NOT NULL;
                    CREATE INDEX tasks_claim_idx
                        ON tasks (status, available_at, created_at, id);
                    CREATE INDEX tasks_ordering_fifo_idx
                        ON tasks (ordering_key, status, created_at, id)
                        WHERE ordering_key IS NOT NULL;
                    CREATE INDEX tasks_completed_at_idx
                        ON tasks (completed_at)
                        WHERE completed_at IS NOT NULL;",
                )
                .await?;
            }
        }

        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .drop_table(Table::drop().table("tasks").to_owned())
            .await
    }
}

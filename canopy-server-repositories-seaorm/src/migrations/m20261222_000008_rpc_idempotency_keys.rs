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
                    "CREATE TABLE rpc_idempotency_keys (
                        tenant_id UUID NOT NULL,
                        user_id UUID NOT NULL,
                        plugin_instance_id UUID NOT NULL,
                        idempotency_key TEXT NOT NULL,
                        request_hash BYTEA NOT NULL,
                        status TEXT NOT NULL,
                        lease_token UUID NULL,
                        locked_until TIMESTAMPTZ NULL,
                        response_kind TEXT NULL,
                        response_body TEXT NULL,
                        error_code TEXT NULL,
                        error_message TEXT NULL,
                        created_at TIMESTAMPTZ NOT NULL,
                        expires_at TIMESTAMPTZ NOT NULL,
                        PRIMARY KEY (tenant_id, user_id, plugin_instance_id, idempotency_key),
                        FOREIGN KEY (tenant_id, user_id)
                            REFERENCES users (tenant_id, id) ON DELETE CASCADE,
                        FOREIGN KEY (tenant_id, plugin_instance_id)
                            REFERENCES plugin_instances (tenant_id, id) ON DELETE CASCADE
                    );
                    CREATE INDEX rpc_idempotency_keys_expires_at
                        ON rpc_idempotency_keys (expires_at);",
                )
                .await?;
            }
            _ => {
                db.execute_unprepared(
                    "CREATE TABLE rpc_idempotency_keys (
                        tenant_id BLOB NOT NULL,
                        user_id BLOB NOT NULL,
                        plugin_instance_id BLOB NOT NULL,
                        idempotency_key TEXT NOT NULL,
                        request_hash BLOB NOT NULL,
                        status TEXT NOT NULL,
                        lease_token BLOB NULL,
                        locked_until TEXT NULL,
                        response_kind TEXT NULL,
                        response_body TEXT NULL,
                        error_code TEXT NULL,
                        error_message TEXT NULL,
                        created_at TEXT NOT NULL,
                        expires_at TEXT NOT NULL,
                        PRIMARY KEY (tenant_id, user_id, plugin_instance_id, idempotency_key),
                        FOREIGN KEY (tenant_id, user_id)
                            REFERENCES users (tenant_id, id) ON DELETE CASCADE,
                        FOREIGN KEY (tenant_id, plugin_instance_id)
                            REFERENCES plugin_instances (tenant_id, id) ON DELETE CASCADE
                    );
                    CREATE INDEX rpc_idempotency_keys_expires_at
                        ON rpc_idempotency_keys (expires_at);",
                )
                .await?;
            }
        }

        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .drop_table(Table::drop().table("rpc_idempotency_keys").to_owned())
            .await
    }
}

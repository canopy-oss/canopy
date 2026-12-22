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
                    "CREATE TABLE webhooks (
                        tenant_id UUID NOT NULL,
                        id UUID NOT NULL,
                        user_id UUID NOT NULL,
                        plugin_instance_id UUID NOT NULL,
                        function TEXT NOT NULL,
                        name TEXT NOT NULL,
                        token_prefix TEXT NOT NULL,
                        token_hash BYTEA NOT NULL UNIQUE,
                        expires_at TIMESTAMPTZ NULL,
                        last_used_at TIMESTAMPTZ NULL,
                        created_at TIMESTAMPTZ NOT NULL,
                        created_by UUID NULL,
                        PRIMARY KEY (tenant_id, id),
                        FOREIGN KEY (tenant_id, user_id)
                            REFERENCES users (tenant_id, id) ON DELETE CASCADE,
                        FOREIGN KEY (tenant_id, plugin_instance_id)
                            REFERENCES plugin_instances (tenant_id, id) ON DELETE CASCADE,
                        FOREIGN KEY (tenant_id, created_by)
                            REFERENCES users (tenant_id, id) ON DELETE SET NULL (created_by)
                    );
                    CREATE INDEX webhooks_tenant_user
                        ON webhooks (tenant_id, user_id);
                    CREATE INDEX webhooks_tenant_instance
                        ON webhooks (tenant_id, plugin_instance_id);",
                )
                .await?;
            }
            _ => {
                db.execute_unprepared(
                    "CREATE TABLE webhooks (
                        tenant_id BLOB NOT NULL,
                        id BLOB NOT NULL,
                        user_id BLOB NOT NULL,
                        plugin_instance_id BLOB NOT NULL,
                        function TEXT NOT NULL,
                        name TEXT NOT NULL,
                        token_prefix TEXT NOT NULL,
                        token_hash BLOB NOT NULL UNIQUE,
                        expires_at TEXT NULL,
                        last_used_at TEXT NULL,
                        created_at TEXT NOT NULL,
                        created_by BLOB NULL,
                        PRIMARY KEY (tenant_id, id),
                        FOREIGN KEY (tenant_id, user_id)
                            REFERENCES users (tenant_id, id) ON DELETE CASCADE,
                        FOREIGN KEY (tenant_id, plugin_instance_id)
                            REFERENCES plugin_instances (tenant_id, id) ON DELETE CASCADE
                    );
                    CREATE INDEX webhooks_tenant_user
                        ON webhooks (tenant_id, user_id);
                    CREATE INDEX webhooks_tenant_instance
                        ON webhooks (tenant_id, plugin_instance_id);
                    CREATE TRIGGER webhooks_clear_created_by
                        BEFORE DELETE ON users
                        BEGIN
                            UPDATE webhooks SET created_by = NULL
                                WHERE tenant_id = OLD.tenant_id AND created_by = OLD.id;
                        END;",
                )
                .await?;
            }
        }

        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();

        if manager.get_database_backend() != DbBackend::Postgres {
            db.execute_unprepared("DROP TRIGGER IF EXISTS webhooks_clear_created_by;")
                .await?;
        }

        manager
            .drop_table(Table::drop().table("webhooks").to_owned())
            .await
    }
}

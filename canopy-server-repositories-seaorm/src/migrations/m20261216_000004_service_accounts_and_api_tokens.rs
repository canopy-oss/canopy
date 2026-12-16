use sea_orm::DbBackend;
use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(false)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();

        match manager.get_database_backend() {
            DbBackend::Postgres => {
                db.execute_unprepared(
                    "ALTER TABLE users
                        ADD COLUMN kind TEXT NOT NULL DEFAULT 'human',
                        ADD COLUMN description TEXT NULL,
                        ADD COLUMN created_by UUID NULL,
                        ALTER COLUMN email DROP NOT NULL,
                        ALTER COLUMN email_key DROP NOT NULL,
                        ADD CONSTRAINT users_kind_check CHECK (kind IN ('human', 'service_account')),
                        ADD CONSTRAINT users_kind_email_check CHECK (
                            (kind = 'human' AND email IS NOT NULL AND email_key IS NOT NULL)
                            OR (kind = 'service_account' AND email IS NULL AND email_key IS NULL)
                        ),
                        ADD CONSTRAINT users_created_by_fk FOREIGN KEY (tenant_id, created_by)
                            REFERENCES users (tenant_id, id) ON DELETE SET NULL (created_by);",
                )
                .await?;
            }
            _ => {
                db.execute_unprepared("PRAGMA foreign_keys = OFF;").await?;

                let result = async {
                    db.execute_unprepared(
                        "CREATE TABLE users_new (
                            tenant_id BLOB NOT NULL,
                            id BLOB NOT NULL,
                            kind TEXT NOT NULL DEFAULT 'human',
                            status TEXT NOT NULL,
                            role TEXT NOT NULL DEFAULT 'member',
                            revision INTEGER NOT NULL,
                            display_name TEXT NOT NULL,
                            email TEXT NULL,
                            email_key TEXT NULL,
                            email_verified BOOLEAN NOT NULL,
                            avatar_url TEXT NULL,
                            description TEXT NULL,
                            created_by BLOB NULL,
                            created_at TEXT NOT NULL,
                            profile_synced_at TEXT NOT NULL,
                            PRIMARY KEY (tenant_id, id),
                            CHECK (kind IN ('human', 'service_account')),
                            CHECK (status IN ('active', 'inactive')),
                            CHECK (role IN ('member', 'admin', 'owner')),
                            CHECK (revision > 0),
                            CHECK (
                                (kind = 'human' AND email IS NOT NULL AND email_key IS NOT NULL)
                                OR (kind = 'service_account' AND email IS NULL AND email_key IS NULL)
                            ),
                            FOREIGN KEY (tenant_id) REFERENCES tenants (id) ON DELETE CASCADE
                        );
                        INSERT INTO users_new (
                            tenant_id, id, kind, status, role, revision, display_name,
                            email, email_key, email_verified, avatar_url, description,
                            created_by, created_at, profile_synced_at
                        )
                        SELECT
                            tenant_id, id, 'human', status, role, revision, display_name,
                            email, email_key, email_verified, avatar_url, NULL,
                            NULL, created_at, profile_synced_at
                        FROM users;
                        DROP TABLE users;
                        ALTER TABLE users_new RENAME TO users;
                        CREATE UNIQUE INDEX user_email ON users (tenant_id, email_key);",
                    )
                    .await
                }
                .await;

                let _ = db.execute_unprepared("PRAGMA foreign_keys = ON;").await;

                result?;
            }
        }

        manager
            .create_table(
                Table::create()
                    .table("api_tokens")
                    .col(ColumnDef::new("tenant_id").uuid().not_null())
                    .col(ColumnDef::new("id").uuid().not_null())
                    .col(ColumnDef::new("user_id").uuid().not_null())
                    .col(ColumnDef::new("name").text().not_null())
                    .col(ColumnDef::new("token_prefix").text().not_null())
                    .col(
                        ColumnDef::new("token_hash")
                            .binary()
                            .not_null()
                            .unique_key(),
                    )
                    .col(ColumnDef::new("scopes").json().not_null())
                    .col(
                        ColumnDef::new("expires_at")
                            .timestamp_with_time_zone()
                            .null(),
                    )
                    .col(
                        ColumnDef::new("revoked_at")
                            .timestamp_with_time_zone()
                            .null(),
                    )
                    .col(
                        ColumnDef::new("last_used_at")
                            .timestamp_with_time_zone()
                            .null(),
                    )
                    .col(
                        ColumnDef::new("created_at")
                            .timestamp_with_time_zone()
                            .not_null(),
                    )
                    .col(ColumnDef::new("created_by").uuid().null())
                    .primary_key(Index::create().col("tenant_id").col("id"))
                    .foreign_key(
                        ForeignKey::create()
                            .from("api_tokens", ("tenant_id", "user_id"))
                            .to("users", ("tenant_id", "id"))
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .to_owned(),
            )
            .await?;

        match manager.get_database_backend() {
            DbBackend::Postgres => {
                db.execute_unprepared(
                    "ALTER TABLE api_tokens
                        ADD CONSTRAINT api_tokens_created_by_fk FOREIGN KEY (tenant_id, created_by)
                            REFERENCES users (tenant_id, id) ON DELETE SET NULL (created_by);",
                )
                .await?;
            }
            _ => {
                db.execute_unprepared(
                    "CREATE TRIGGER users_clear_created_by
                        BEFORE DELETE ON users
                        BEGIN
                            UPDATE users SET created_by = NULL
                                WHERE tenant_id = OLD.tenant_id AND created_by = OLD.id;
                            UPDATE api_tokens SET created_by = NULL
                                WHERE tenant_id = OLD.tenant_id AND created_by = OLD.id;
                        END;",
                )
                .await?;
            }
        }

        manager
            .create_index(
                Index::create()
                    .name("api_tokens_tenant_user")
                    .table("api_tokens")
                    .col("tenant_id")
                    .col("user_id")
                    .to_owned(),
            )
            .await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();

        if manager.get_database_backend() != DbBackend::Postgres {
            db.execute_unprepared("DROP TRIGGER IF EXISTS users_clear_created_by;")
                .await?;
        }

        manager
            .drop_table(Table::drop().table("api_tokens").to_owned())
            .await?;

        match manager.get_database_backend() {
            DbBackend::Postgres => {
                db.execute_unprepared(
                    "DELETE FROM users WHERE kind = 'service_account';
                     ALTER TABLE users
                        DROP CONSTRAINT IF EXISTS users_created_by_fk,
                        DROP CONSTRAINT IF EXISTS users_kind_email_check,
                        DROP CONSTRAINT IF EXISTS users_kind_check,
                        DROP COLUMN created_by,
                        DROP COLUMN description,
                        DROP COLUMN kind,
                        ALTER COLUMN email SET NOT NULL,
                        ALTER COLUMN email_key SET NOT NULL;",
                )
                .await?;
            }
            _ => {
                db.execute_unprepared("PRAGMA foreign_keys = OFF;").await?;

                let result = async {
                    db.execute_unprepared(
                        "CREATE TABLE users_old (
                            tenant_id BLOB NOT NULL,
                            id BLOB NOT NULL,
                            status TEXT NOT NULL,
                            role TEXT NOT NULL DEFAULT 'member',
                            revision INTEGER NOT NULL,
                            display_name TEXT NOT NULL,
                            email TEXT NOT NULL,
                            email_key TEXT NOT NULL,
                            email_verified BOOLEAN NOT NULL,
                            avatar_url TEXT NULL,
                            created_at TEXT NOT NULL,
                            profile_synced_at TEXT NOT NULL,
                            PRIMARY KEY (tenant_id, id),
                            CHECK (status IN ('active', 'inactive')),
                            CHECK (role IN ('member', 'admin', 'owner')),
                            CHECK (revision > 0),
                            FOREIGN KEY (tenant_id) REFERENCES tenants (id) ON DELETE CASCADE
                        );
                        INSERT INTO users_old (
                            tenant_id, id, status, role, revision, display_name,
                            email, email_key, email_verified, avatar_url,
                            created_at, profile_synced_at
                        )
                        SELECT
                            tenant_id, id, status, role, revision, display_name,
                            email, email_key, email_verified, avatar_url,
                            created_at, profile_synced_at
                        FROM users
                        WHERE kind = 'human';
                        DROP TABLE users;
                        ALTER TABLE users_old RENAME TO users;
                        CREATE UNIQUE INDEX user_email ON users (tenant_id, email_key);",
                    )
                    .await
                }
                .await;

                let _ = db.execute_unprepared("PRAGMA foreign_keys = ON;").await;

                result?;
            }
        }

        Ok(())
    }
}

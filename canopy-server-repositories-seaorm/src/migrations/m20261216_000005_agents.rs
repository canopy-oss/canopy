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
                    "BEGIN;
                     ALTER TABLE users
                        ADD COLUMN system_prompt TEXT NULL,
                        ADD COLUMN agent_transport JSONB NULL,
                        DROP CONSTRAINT IF EXISTS users_kind_check,
                        DROP CONSTRAINT IF EXISTS users_kind_email_check,
                        ADD CONSTRAINT users_kind_check CHECK (kind IN ('human', 'service_account', 'agent')),
                        ADD CONSTRAINT users_kind_profile_check CHECK (
                            (kind = 'human' AND email IS NOT NULL AND email_key IS NOT NULL AND description IS NULL AND system_prompt IS NULL AND agent_transport IS NULL)
                            OR (kind = 'service_account' AND email IS NULL AND email_key IS NULL AND system_prompt IS NULL AND agent_transport IS NULL)
                            OR (kind = 'agent' AND email IS NULL AND email_key IS NULL AND agent_transport IS NOT NULL)
                        );
                     COMMIT;",
                )
                .await?;
            }
            _ => {
                db.execute_unprepared("PRAGMA foreign_keys = OFF;").await?;

                let result = async {
                    db.execute_unprepared(
                        "BEGIN IMMEDIATE;
                         CREATE TABLE users_new (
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
                            system_prompt TEXT NULL,
                            agent_transport TEXT NULL,
                            created_by BLOB NULL,
                            created_at TEXT NOT NULL,
                            profile_synced_at TEXT NOT NULL,
                            PRIMARY KEY (tenant_id, id),
                            CHECK (kind IN ('human', 'service_account', 'agent')),
                            CHECK (status IN ('active', 'inactive')),
                            CHECK (role IN ('member', 'admin', 'owner')),
                            CHECK (revision > 0),
                            CHECK (
                                (kind = 'human' AND email IS NOT NULL AND email_key IS NOT NULL AND description IS NULL AND system_prompt IS NULL AND agent_transport IS NULL)
                                OR (kind = 'service_account' AND email IS NULL AND email_key IS NULL AND system_prompt IS NULL AND agent_transport IS NULL)
                                OR (kind = 'agent' AND email IS NULL AND email_key IS NULL AND agent_transport IS NOT NULL)
                            ),
                            FOREIGN KEY (tenant_id) REFERENCES tenants (id) ON DELETE CASCADE
                        );
                        INSERT INTO users_new (
                            tenant_id, id, kind, status, role, revision, display_name,
                            email, email_key, email_verified, avatar_url, description,
                            system_prompt, agent_transport, created_by, created_at, profile_synced_at
                        )
                        SELECT
                            tenant_id, id, kind, status, role, revision, display_name,
                            email, email_key, email_verified, avatar_url,
                            CASE WHEN kind = 'human' THEN NULL ELSE description END,
                            NULL, NULL, created_by, created_at, profile_synced_at
                        FROM users;
                        DROP TABLE users;
                        ALTER TABLE users_new RENAME TO users;
                        CREATE UNIQUE INDEX user_email ON users (tenant_id, email_key);
                        CREATE TRIGGER users_clear_created_by
                            BEFORE DELETE ON users
                            BEGIN
                                UPDATE users SET created_by = NULL
                                    WHERE tenant_id = OLD.tenant_id AND created_by = OLD.id;
                                UPDATE api_tokens SET created_by = NULL
                                    WHERE tenant_id = OLD.tenant_id AND created_by = OLD.id;
                            END;
                        COMMIT;",
                    )
                    .await
                }
                .await;

                if result.is_err() {
                    let _ = db.execute_unprepared("ROLLBACK;").await;
                }

                let _ = db.execute_unprepared("PRAGMA foreign_keys = ON;").await;

                result?;
            }
        }

        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();

        match manager.get_database_backend() {
            DbBackend::Postgres => {
                db.execute_unprepared(
                    "BEGIN;
                     DELETE FROM users WHERE kind = 'agent';
                     ALTER TABLE users
                        DROP CONSTRAINT IF EXISTS users_kind_profile_check,
                        DROP CONSTRAINT IF EXISTS users_kind_check,
                        DROP COLUMN agent_transport,
                        DROP COLUMN system_prompt,
                        ADD CONSTRAINT users_kind_check CHECK (kind IN ('human', 'service_account')),
                        ADD CONSTRAINT users_kind_email_check CHECK (
                            (kind = 'human' AND email IS NOT NULL AND email_key IS NOT NULL)
                            OR (kind = 'service_account' AND email IS NULL AND email_key IS NULL)
                        );
                     COMMIT;",
                )
                .await?;
            }
            _ => {
                // Delete agent users before disabling foreign keys.
                db.execute_unprepared("DELETE FROM users WHERE kind = 'agent';")
                    .await?;

                db.execute_unprepared("PRAGMA foreign_keys = OFF;").await?;

                let result = async {
                    db.execute_unprepared(
                        "BEGIN IMMEDIATE;
                         CREATE TABLE users_old (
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
                        INSERT INTO users_old (
                            tenant_id, id, kind, status, role, revision, display_name,
                            email, email_key, email_verified, avatar_url, description,
                            created_by, created_at, profile_synced_at
                        )
                        SELECT
                            tenant_id, id, kind, status, role, revision, display_name,
                            email, email_key, email_verified, avatar_url, description,
                            created_by, created_at, profile_synced_at
                        FROM users
                        WHERE kind IN ('human', 'service_account');
                        DROP TABLE users;
                        ALTER TABLE users_old RENAME TO users;
                        CREATE UNIQUE INDEX user_email ON users (tenant_id, email_key);
                        CREATE TRIGGER users_clear_created_by
                            BEFORE DELETE ON users
                            BEGIN
                                UPDATE users SET created_by = NULL
                                    WHERE tenant_id = OLD.tenant_id AND created_by = OLD.id;
                                UPDATE api_tokens SET created_by = NULL
                                    WHERE tenant_id = OLD.tenant_id AND created_by = OLD.id;
                            END;
                        COMMIT;",
                    )
                    .await
                }
                .await;

                if result.is_err() {
                    let _ = db.execute_unprepared("ROLLBACK;").await;
                }

                let _ = db.execute_unprepared("PRAGMA foreign_keys = ON;").await;

                result?;
            }
        }

        Ok(())
    }
}

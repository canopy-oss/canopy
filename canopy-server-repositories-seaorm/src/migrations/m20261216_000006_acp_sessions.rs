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
                    "CREATE TABLE acp_sessions (
                        tenant_id UUID NOT NULL,
                        id UUID NOT NULL,
                        agent_user_id UUID NOT NULL,
                        status TEXT NOT NULL,
                        remote_session_id TEXT NULL,
                        created_at TIMESTAMPTZ NOT NULL,
                        PRIMARY KEY (tenant_id, id),
                        CHECK (status IN ('creating', 'ready', 'failed')),
                        CHECK (
                            (status IN ('creating', 'failed') AND remote_session_id IS NULL)
                            OR (status = 'ready' AND remote_session_id IS NOT NULL AND length(remote_session_id) > 0)
                        ),
                        FOREIGN KEY (tenant_id, agent_user_id)
                            REFERENCES users (tenant_id, id) ON DELETE CASCADE
                    );
                    CREATE INDEX acp_sessions_tenant_agent
                        ON acp_sessions (tenant_id, agent_user_id, created_at DESC);
                    CREATE TABLE acp_session_subscriptions (
                        tenant_id UUID NOT NULL,
                        id UUID NOT NULL,
                        session_id UUID NOT NULL,
                        plugin_instance_id UUID NOT NULL,
                        event_name TEXT NULL,
                        filter JSONB NULL,
                        created_at TIMESTAMPTZ NOT NULL,
                        PRIMARY KEY (tenant_id, id),
                        FOREIGN KEY (tenant_id, session_id)
                            REFERENCES acp_sessions (tenant_id, id) ON DELETE CASCADE,
                        FOREIGN KEY (tenant_id, plugin_instance_id)
                            REFERENCES plugin_instances (tenant_id, id) ON DELETE CASCADE
                    );
                    CREATE INDEX acp_session_subscriptions_lookup
                        ON acp_session_subscriptions (tenant_id, plugin_instance_id, event_name);
                    CREATE INDEX acp_session_subscriptions_session
                        ON acp_session_subscriptions (tenant_id, session_id);
                    ALTER TABLE api_tokens
                        ADD COLUMN acp_session_id UUID NULL,
                        ADD CONSTRAINT api_tokens_acp_session_fk
                            FOREIGN KEY (tenant_id, acp_session_id)
                            REFERENCES acp_sessions (tenant_id, id) ON DELETE CASCADE;",
                )
                .await?;
            }
            _ => {
                db.execute_unprepared(
                    "CREATE TABLE acp_sessions (
                        tenant_id BLOB NOT NULL,
                        id BLOB NOT NULL,
                        agent_user_id BLOB NOT NULL,
                        status TEXT NOT NULL,
                        remote_session_id TEXT NULL,
                        created_at TEXT NOT NULL,
                        PRIMARY KEY (tenant_id, id),
                        CHECK (status IN ('creating', 'ready', 'failed')),
                        CHECK (
                            (status IN ('creating', 'failed') AND remote_session_id IS NULL)
                            OR (status = 'ready' AND remote_session_id IS NOT NULL AND length(remote_session_id) > 0)
                        ),
                        FOREIGN KEY (tenant_id, agent_user_id)
                            REFERENCES users (tenant_id, id) ON DELETE CASCADE
                    );
                    CREATE INDEX acp_sessions_tenant_agent
                        ON acp_sessions (tenant_id, agent_user_id, created_at DESC);
                    CREATE TABLE acp_session_subscriptions (
                        tenant_id BLOB NOT NULL,
                        id BLOB NOT NULL,
                        session_id BLOB NOT NULL,
                        plugin_instance_id BLOB NOT NULL,
                        event_name TEXT NULL,
                        filter TEXT NULL,
                        created_at TEXT NOT NULL,
                        PRIMARY KEY (tenant_id, id),
                        FOREIGN KEY (tenant_id, session_id)
                            REFERENCES acp_sessions (tenant_id, id) ON DELETE CASCADE,
                        FOREIGN KEY (tenant_id, plugin_instance_id)
                            REFERENCES plugin_instances (tenant_id, id) ON DELETE CASCADE
                    );
                    CREATE INDEX acp_session_subscriptions_lookup
                        ON acp_session_subscriptions (tenant_id, plugin_instance_id, event_name);
                    CREATE INDEX acp_session_subscriptions_session
                        ON acp_session_subscriptions (tenant_id, session_id);
                    ALTER TABLE api_tokens
                        ADD COLUMN acp_session_id BLOB NULL;",
                )
                .await?;
            }
        }

        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();

        match manager.get_database_backend() {
            DbBackend::Postgres => {
                db.execute_unprepared(
                    "ALTER TABLE api_tokens DROP CONSTRAINT IF EXISTS api_tokens_acp_session_fk;
                     ALTER TABLE api_tokens DROP COLUMN IF EXISTS acp_session_id;",
                )
                .await?;
            }
            _ => {
                db.execute_unprepared("ALTER TABLE api_tokens DROP COLUMN acp_session_id;")
                    .await?;
            }
        }

        manager
            .drop_table(Table::drop().table("acp_session_subscriptions").to_owned())
            .await?;

        manager
            .drop_table(Table::drop().table("acp_sessions").to_owned())
            .await
    }
}

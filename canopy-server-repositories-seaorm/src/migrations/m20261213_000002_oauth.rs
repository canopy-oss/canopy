use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .create_table(
                Table::create()
                    .table("oauth_pending_authorizations")
                    .col(ColumnDef::new("id").uuid().not_null())
                    .col(ColumnDef::new("client_id").text().not_null())
                    .col(ColumnDef::new("client_name").text().not_null())
                    .col(ColumnDef::new("redirect_uri").text().not_null())
                    .col(
                        ColumnDef::new("redirect_uri_was_explicit")
                            .boolean()
                            .not_null(),
                    )
                    .col(ColumnDef::new("state").text().null())
                    .col(ColumnDef::new("code_challenge").text().not_null())
                    .col(ColumnDef::new("resource").text().not_null())
                    .col(ColumnDef::new("scopes").json().not_null())
                    .col(ColumnDef::new("browser_binding_hash").text().not_null())
                    .col(ColumnDef::new("reviewed_tenant_id").uuid().null())
                    .col(ColumnDef::new("reviewed_user_id").uuid().null())
                    .col(ColumnDef::new("reviewed_session_id").uuid().null())
                    .col(
                        ColumnDef::new("created_at")
                            .timestamp_with_time_zone()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new("expires_at")
                            .timestamp_with_time_zone()
                            .not_null(),
                    )
                    .primary_key(Index::create().col("id"))
                    .to_owned(),
            )
            .await?;

        manager
            .create_index(
                Index::create()
                    .name("oauth_pending_authorizations_expires_at")
                    .table("oauth_pending_authorizations")
                    .col("expires_at")
                    .to_owned(),
            )
            .await?;

        manager
            .create_table(
                Table::create()
                    .table("oauth_clients")
                    .col(ColumnDef::new("client_id").text().not_null())
                    .col(ColumnDef::new("payload").text().not_null())
                    .primary_key(Index::create().col("client_id"))
                    .to_owned(),
            )
            .await?;

        manager
            .create_table(
                Table::create()
                    .table("oauth_device_grants")
                    .col(ColumnDef::new("device_code").text().not_null())
                    .col(ColumnDef::new("user_code_norm").text().not_null())
                    .col(ColumnDef::new("client_id").text().not_null())
                    .col(ColumnDef::new("subject").text().null())
                    .col(ColumnDef::new("expires_at_ns").big_integer().not_null())
                    .col(ColumnDef::new("payload").text().not_null())
                    .primary_key(Index::create().col("device_code"))
                    .index(
                        Index::create()
                            .name("oauth_device_grants_user_code_norm")
                            .unique()
                            .col("user_code_norm"),
                    )
                    .to_owned(),
            )
            .await?;

        manager
            .create_index(
                Index::create()
                    .name("oauth_device_grants_client_id")
                    .table("oauth_device_grants")
                    .col("client_id")
                    .to_owned(),
            )
            .await?;

        manager
            .create_index(
                Index::create()
                    .name("oauth_device_grants_expires_at_ns")
                    .table("oauth_device_grants")
                    .col("expires_at_ns")
                    .to_owned(),
            )
            .await?;

        manager
            .create_table(
                Table::create()
                    .table("oauth_authorization_codes")
                    .col(ColumnDef::new("code").text().not_null())
                    .col(ColumnDef::new("client_id").text().not_null())
                    .col(ColumnDef::new("subject").text().not_null())
                    .col(ColumnDef::new("expires_at_ns").big_integer().not_null())
                    .col(ColumnDef::new("payload").text().not_null())
                    .primary_key(Index::create().col("code"))
                    .to_owned(),
            )
            .await?;

        manager
            .create_index(
                Index::create()
                    .name("oauth_authorization_codes_client_subject")
                    .table("oauth_authorization_codes")
                    .col("client_id")
                    .col("subject")
                    .to_owned(),
            )
            .await?;

        manager
            .create_index(
                Index::create()
                    .name("oauth_authorization_codes_expires_at_ns")
                    .table("oauth_authorization_codes")
                    .col("expires_at_ns")
                    .to_owned(),
            )
            .await?;

        manager
            .create_table(
                Table::create()
                    .table("oauth_access_tokens")
                    .col(ColumnDef::new("access_token").text().not_null())
                    .col(ColumnDef::new("client_id").text().not_null())
                    .col(ColumnDef::new("subject").text().null())
                    .col(ColumnDef::new("family_id").text().null())
                    .col(ColumnDef::new("expires_at_ns").big_integer().not_null())
                    .col(ColumnDef::new("payload").text().not_null())
                    .primary_key(Index::create().col("access_token"))
                    .to_owned(),
            )
            .await?;

        manager
            .create_index(
                Index::create()
                    .name("oauth_access_tokens_client_subject")
                    .table("oauth_access_tokens")
                    .col("client_id")
                    .col("subject")
                    .to_owned(),
            )
            .await?;

        manager
            .create_index(
                Index::create()
                    .name("oauth_access_tokens_family_id")
                    .table("oauth_access_tokens")
                    .col("family_id")
                    .to_owned(),
            )
            .await?;

        manager
            .create_index(
                Index::create()
                    .name("oauth_access_tokens_expires_at_ns")
                    .table("oauth_access_tokens")
                    .col("expires_at_ns")
                    .to_owned(),
            )
            .await?;

        manager
            .create_table(
                Table::create()
                    .table("oauth_refresh_tokens")
                    .col(ColumnDef::new("refresh_token").text().not_null())
                    .col(ColumnDef::new("client_id").text().not_null())
                    .col(ColumnDef::new("subject").text().null())
                    .col(ColumnDef::new("family_id").text().not_null())
                    .col(ColumnDef::new("expires_at_ns").big_integer().null())
                    .col(ColumnDef::new("payload").text().not_null())
                    .primary_key(Index::create().col("refresh_token"))
                    .to_owned(),
            )
            .await?;

        manager
            .create_index(
                Index::create()
                    .name("oauth_refresh_tokens_client_subject")
                    .table("oauth_refresh_tokens")
                    .col("client_id")
                    .col("subject")
                    .to_owned(),
            )
            .await?;

        manager
            .create_index(
                Index::create()
                    .name("oauth_refresh_tokens_family_id")
                    .table("oauth_refresh_tokens")
                    .col("family_id")
                    .to_owned(),
            )
            .await?;

        manager
            .create_index(
                Index::create()
                    .name("oauth_refresh_tokens_expires_at_ns")
                    .table("oauth_refresh_tokens")
                    .col("expires_at_ns")
                    .to_owned(),
            )
            .await?;

        manager
            .create_table(
                Table::create()
                    .table("oauth_consents")
                    .col(ColumnDef::new("consent_id").text().not_null())
                    .col(ColumnDef::new("client_id").text().not_null())
                    .col(ColumnDef::new("subject").text().not_null())
                    .col(ColumnDef::new("payload").text().not_null())
                    .primary_key(Index::create().col("consent_id"))
                    .index(
                        Index::create()
                            .name("oauth_consents_client_subject")
                            .unique()
                            .col("client_id")
                            .col("subject"),
                    )
                    .to_owned(),
            )
            .await?;

        manager
            .create_index(
                Index::create()
                    .name("oauth_consents_subject")
                    .table("oauth_consents")
                    .col("subject")
                    .to_owned(),
            )
            .await?;

        manager
            .create_table(
                Table::create()
                    .table("oauth_revocation_barriers")
                    .col(ColumnDef::new("kind").text().not_null())
                    .col(ColumnDef::new("scope_a").text().not_null())
                    .col(ColumnDef::new("scope_b").text().not_null())
                    .col(ColumnDef::new("recorded_at_ns").big_integer().not_null())
                    .col(ColumnDef::new("until_ns").big_integer().not_null())
                    .primary_key(Index::create().col("kind").col("scope_a").col("scope_b"))
                    .to_owned(),
            )
            .await?;

        manager
            .create_index(
                Index::create()
                    .name("oauth_revocation_barriers_until_ns")
                    .table("oauth_revocation_barriers")
                    .col("until_ns")
                    .to_owned(),
            )
            .await?;

        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        for table in [
            "oauth_revocation_barriers",
            "oauth_consents",
            "oauth_refresh_tokens",
            "oauth_access_tokens",
            "oauth_authorization_codes",
            "oauth_device_grants",
            "oauth_clients",
            "oauth_pending_authorizations",
        ] {
            manager
                .drop_table(Table::drop().table(table).to_owned())
                .await?;
        }

        Ok(())
    }
}

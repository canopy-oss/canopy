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
                    .table("oauth_grants")
                    .col(ColumnDef::new("id").uuid().not_null())
                    .col(ColumnDef::new("tenant_id").uuid().not_null())
                    .col(ColumnDef::new("user_id").uuid().not_null())
                    .col(ColumnDef::new("client_id").text().not_null())
                    .col(ColumnDef::new("client_name").text().not_null())
                    .col(ColumnDef::new("resource").text().not_null())
                    .col(ColumnDef::new("scopes").json().not_null())
                    .col(
                        ColumnDef::new("created_at")
                            .timestamp_with_time_zone()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new("last_used_at")
                            .timestamp_with_time_zone()
                            .null(),
                    )
                    .col(
                        ColumnDef::new("revoked_at")
                            .timestamp_with_time_zone()
                            .null(),
                    )
                    .primary_key(Index::create().col("id"))
                    .foreign_key(
                        ForeignKey::create()
                            .from("oauth_grants", ("tenant_id", "user_id"))
                            .to("users", ("tenant_id", "id"))
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .to_owned(),
            )
            .await?;

        manager
            .create_index(
                Index::create()
                    .name("oauth_grants_tenant_user")
                    .table("oauth_grants")
                    .col("tenant_id")
                    .col("user_id")
                    .to_owned(),
            )
            .await?;

        manager
            .create_table(
                Table::create()
                    .table("oauth_authorization_codes")
                    .col(ColumnDef::new("code_hash").text().not_null())
                    .col(ColumnDef::new("tenant_id").uuid().not_null())
                    .col(ColumnDef::new("user_id").uuid().not_null())
                    .col(ColumnDef::new("client_id").text().not_null())
                    .col(ColumnDef::new("client_name").text().not_null())
                    .col(ColumnDef::new("redirect_uri").text().not_null())
                    .col(ColumnDef::new("code_challenge").text().not_null())
                    .col(ColumnDef::new("resource").text().not_null())
                    .col(ColumnDef::new("scopes").json().not_null())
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
                    .col(
                        ColumnDef::new("redeemed_at")
                            .timestamp_with_time_zone()
                            .null(),
                    )
                    .col(ColumnDef::new("grant_id").uuid().null())
                    .primary_key(Index::create().col("code_hash"))
                    .foreign_key(
                        ForeignKey::create()
                            .from("oauth_authorization_codes", ("tenant_id", "user_id"))
                            .to("users", ("tenant_id", "id"))
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .foreign_key(
                        ForeignKey::create()
                            .from("oauth_authorization_codes", "grant_id")
                            .to("oauth_grants", "id")
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .to_owned(),
            )
            .await?;

        manager
            .create_index(
                Index::create()
                    .name("oauth_authorization_codes_expires_at")
                    .table("oauth_authorization_codes")
                    .col("expires_at")
                    .to_owned(),
            )
            .await?;

        manager
            .create_table(
                Table::create()
                    .table("oauth_access_tokens")
                    .col(ColumnDef::new("id").uuid().not_null())
                    .col(ColumnDef::new("grant_id").uuid().not_null())
                    .col(ColumnDef::new("token_hash").text().not_null())
                    .col(ColumnDef::new("scopes").json().not_null())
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
                    .index(
                        Index::create()
                            .name("oauth_access_tokens_token_hash")
                            .unique()
                            .col("token_hash"),
                    )
                    .foreign_key(
                        ForeignKey::create()
                            .from("oauth_access_tokens", "grant_id")
                            .to("oauth_grants", "id")
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .to_owned(),
            )
            .await?;

        manager
            .create_index(
                Index::create()
                    .name("oauth_access_tokens_grant_id")
                    .table("oauth_access_tokens")
                    .col("grant_id")
                    .to_owned(),
            )
            .await?;

        manager
            .create_index(
                Index::create()
                    .name("oauth_access_tokens_expires_at")
                    .table("oauth_access_tokens")
                    .col("expires_at")
                    .to_owned(),
            )
            .await?;

        manager
            .create_table(
                Table::create()
                    .table("oauth_refresh_tokens")
                    .col(ColumnDef::new("id").uuid().not_null())
                    .col(ColumnDef::new("grant_id").uuid().not_null())
                    .col(ColumnDef::new("token_hash").text().not_null())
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
                    .col(ColumnDef::new("used_at").timestamp_with_time_zone().null())
                    .primary_key(Index::create().col("id"))
                    .index(
                        Index::create()
                            .name("oauth_refresh_tokens_token_hash")
                            .unique()
                            .col("token_hash"),
                    )
                    .foreign_key(
                        ForeignKey::create()
                            .from("oauth_refresh_tokens", "grant_id")
                            .to("oauth_grants", "id")
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .to_owned(),
            )
            .await?;

        manager
            .create_index(
                Index::create()
                    .name("oauth_refresh_tokens_grant_id")
                    .table("oauth_refresh_tokens")
                    .col("grant_id")
                    .to_owned(),
            )
            .await?;

        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .drop_table(Table::drop().table("oauth_refresh_tokens").to_owned())
            .await?;

        manager
            .drop_table(Table::drop().table("oauth_access_tokens").to_owned())
            .await?;

        manager
            .drop_table(Table::drop().table("oauth_authorization_codes").to_owned())
            .await?;

        manager
            .drop_table(Table::drop().table("oauth_grants").to_owned())
            .await?;

        manager
            .drop_table(
                Table::drop()
                    .table("oauth_pending_authorizations")
                    .to_owned(),
            )
            .await?;

        Ok(())
    }
}

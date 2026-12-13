use sea_orm::DbBackend;
use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let collation = match manager.get_database_backend() {
            DbBackend::Postgres => "COLLATE \"C\"",
            _ => "COLLATE BINARY",
        };

        manager
            .create_table(
                Table::create()
                    .table("tenants")
                    .col(ColumnDef::new("id").uuid().not_null())
                    .col(ColumnDef::new("slug").text().not_null())
                    .col(ColumnDef::new("auth_config").json().not_null())
                    .primary_key(Index::create().col("id"))
                    .index(Index::create().name("tenant_slug").unique().col("slug"))
                    .to_owned(),
            )
            .await?;

        manager
            .create_table(
                Table::create()
                    .table("users")
                    .col(ColumnDef::new("tenant_id").uuid().not_null())
                    .col(ColumnDef::new("id").uuid().not_null())
                    .col(ColumnDef::new("status").text().not_null())
                    .col(ColumnDef::new("role").text().not_null().default("member"))
                    .col(ColumnDef::new("revision").big_integer().not_null())
                    .col(ColumnDef::new("display_name").text().not_null())
                    .col(ColumnDef::new("email").text().not_null())
                    .col(ColumnDef::new("email_key").text().not_null())
                    .col(ColumnDef::new("email_verified").boolean().not_null())
                    .col(ColumnDef::new("avatar_url").text().null())
                    .col(
                        ColumnDef::new("created_at")
                            .timestamp_with_time_zone()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new("profile_synced_at")
                            .timestamp_with_time_zone()
                            .not_null(),
                    )
                    .primary_key(Index::create().col("tenant_id").col("id"))
                    .check(Expr::cust("status IN ('active', 'inactive')"))
                    .check(Expr::cust("role IN ('member', 'admin', 'owner')"))
                    .check(Expr::cust("revision > 0"))
                    .index(
                        Index::create()
                            .name("user_email")
                            .unique()
                            .col("tenant_id")
                            .col("email_key"),
                    )
                    .foreign_key(
                        ForeignKey::create()
                            .from("users", "tenant_id")
                            .to("tenants", "id")
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .to_owned(),
            )
            .await?;

        manager
            .create_table(
                Table::create()
                    .table("user_identities")
                    .col(ColumnDef::new("tenant_id").uuid().not_null())
                    .col(ColumnDef::new("id").uuid().not_null())
                    .col(ColumnDef::new("user_id").uuid().not_null())
                    .col(ColumnDef::new("issuer").text().not_null())
                    .col(ColumnDef::new("subject").text().not_null())
                    .col(
                        ColumnDef::new("created_at")
                            .timestamp_with_time_zone()
                            .not_null(),
                    )
                    .primary_key(Index::create().col("tenant_id").col("id"))
                    .index(
                        Index::create()
                            .name("user_identity_issuer_subject")
                            .unique()
                            .col("tenant_id")
                            .col("issuer")
                            .col("subject"),
                    )
                    .index(
                        Index::create()
                            .name("user_identity_user_issuer")
                            .unique()
                            .col("tenant_id")
                            .col("user_id")
                            .col("issuer"),
                    )
                    .foreign_key(
                        ForeignKey::create()
                            .from("user_identities", ("tenant_id", "user_id"))
                            .to("users", ("tenant_id", "id"))
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .to_owned(),
            )
            .await?;

        manager
            .create_index(
                Index::create()
                    .name("user_identity_user")
                    .table("user_identities")
                    .col("tenant_id")
                    .col("user_id")
                    .to_owned(),
            )
            .await?;

        manager
            .create_table(
                Table::create()
                    .table("pending_logins")
                    .col(ColumnDef::new("tenant_id").uuid().not_null())
                    .col(ColumnDef::new("state").text().not_null())
                    .col(ColumnDef::new("nonce").text().not_null())
                    .col(ColumnDef::new("pkce_verifier").text().not_null())
                    .col(ColumnDef::new("browser_binding_hash").text().not_null())
                    .col(ColumnDef::new("expected_issuer").text().not_null())
                    .col(ColumnDef::new("oidc_config_hash").text().not_null())
                    .col(ColumnDef::new("redirect_uri").text().not_null())
                    .col(ColumnDef::new("max_age_seconds").big_integer().null())
                    .col(
                        ColumnDef::new("created_at")
                            .timestamp_with_time_zone()
                            .not_null(),
                    )
                    .col(ColumnDef::new("return_path").text().not_null())
                    .col(
                        ColumnDef::new("expires_at")
                            .timestamp_with_time_zone()
                            .not_null(),
                    )
                    .primary_key(Index::create().col("tenant_id").col("state"))
                    .check(Expr::cust("max_age_seconds >= 0"))
                    .foreign_key(
                        ForeignKey::create()
                            .from("pending_logins", "tenant_id")
                            .to("tenants", "id")
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .to_owned(),
            )
            .await?;

        manager
            .create_index(
                Index::create()
                    .name("pending_login_expiry")
                    .table("pending_logins")
                    .col("expires_at")
                    .to_owned(),
            )
            .await?;

        manager
            .create_table(
                Table::create()
                    .table("plugin_instances")
                    .col(ColumnDef::new("tenant_id").uuid().not_null())
                    .col(ColumnDef::new("id").uuid().not_null())
                    .col(ColumnDef::new("name").text().not_null())
                    .col(ColumnDef::new("version").text().not_null())
                    .col(ColumnDef::new("parent_id").uuid().null())
                    .col(ColumnDef::new("config").json().not_null())
                    .col(ColumnDef::new("metadata").json().not_null().default("{}"))
                    .col(
                        ColumnDef::new("access_mode")
                            .text()
                            .not_null()
                            .default("public"),
                    )
                    .col(
                        ColumnDef::new("created_at")
                            .timestamp_with_time_zone()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new("updated_at")
                            .timestamp_with_time_zone()
                            .not_null(),
                    )
                    .col(ColumnDef::new("created_by").uuid().not_null())
                    .col(ColumnDef::new("updated_by").uuid().not_null())
                    .primary_key(Index::create().col("tenant_id").col("id"))
                    .check(Expr::cust(
                        "access_mode IN ('public', 'membership', 'inherited')",
                    ))
                    .foreign_key(
                        ForeignKey::create()
                            .from("plugin_instances", "tenant_id")
                            .to("tenants", "id")
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .foreign_key(
                        ForeignKey::create()
                            .from("plugin_instances", ("tenant_id", "parent_id"))
                            .to("plugin_instances", ("tenant_id", "id"))
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .to_owned(),
            )
            .await?;

        manager
            .create_index(
                Index::create()
                    .name("plugin_instance_parent")
                    .table("plugin_instances")
                    .col("tenant_id")
                    .col("parent_id")
                    .to_owned(),
            )
            .await?;

        manager
            .create_table(
                Table::create()
                    .table("tenant_root_plugins")
                    .col(ColumnDef::new("tenant_id").uuid().not_null())
                    .col(ColumnDef::new("plugin_instance_id").uuid().not_null())
                    .primary_key(Index::create().col("tenant_id"))
                    .foreign_key(
                        ForeignKey::create()
                            .from("tenant_root_plugins", ("tenant_id", "plugin_instance_id"))
                            .to("plugin_instances", ("tenant_id", "id"))
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .to_owned(),
            )
            .await?;

        manager
            .create_table(
                Table::create()
                    .table("plugin_objects")
                    .col(ColumnDef::new("tenant_id").uuid().not_null())
                    .col(ColumnDef::new("plugin_instance_id").uuid().not_null())
                    .col(
                        ColumnDef::new("collection_key")
                            .text()
                            .not_null()
                            .extra(collation),
                    )
                    .col(
                        ColumnDef::new("range_key")
                            .text()
                            .not_null()
                            .extra(collation),
                    )
                    .col(ColumnDef::new("revision").big_integer().not_null())
                    .col(
                        ColumnDef::new("created_at")
                            .timestamp_with_time_zone()
                            .not_null(),
                    )
                    .col(
                        ColumnDef::new("updated_at")
                            .timestamp_with_time_zone()
                            .not_null(),
                    )
                    .col(ColumnDef::new("created_by").uuid().not_null())
                    .col(ColumnDef::new("updated_by").uuid().not_null())
                    .col(ColumnDef::new("value").json().not_null())
                    .primary_key(
                        Index::create()
                            .col("tenant_id")
                            .col("plugin_instance_id")
                            .col("collection_key")
                            .col("range_key"),
                    )
                    .check(Expr::cust("revision > 0"))
                    .check(Expr::cust("length(collection_key) > 0"))
                    .foreign_key(
                        ForeignKey::create()
                            .from("plugin_objects", ("tenant_id", "plugin_instance_id"))
                            .to("plugin_instances", ("tenant_id", "id"))
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .to_owned(),
            )
            .await?;

        manager
            .create_index(
                Index::create()
                    .name("plugin_instances_directory")
                    .table("plugin_instances")
                    .col("tenant_id")
                    .col("parent_id")
                    .col("created_at")
                    .col("id")
                    .to_owned(),
            )
            .await?;

        manager
            .create_table(
                Table::create()
                    .table("user_groups")
                    .col(ColumnDef::new("tenant_id").uuid().not_null())
                    .col(ColumnDef::new("id").uuid().not_null())
                    .col(ColumnDef::new("created_by").uuid().not_null())
                    .col(ColumnDef::new("name").text().not_null())
                    .primary_key(Index::create().col("tenant_id").col("id"))
                    .foreign_key(
                        ForeignKey::create()
                            .from("user_groups", "tenant_id")
                            .to("tenants", "id")
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .to_owned(),
            )
            .await?;

        for (table, owner, owners, member, members) in [
            (
                "user_group_members",
                "group_id",
                "user_groups",
                "user_id",
                "users",
            ),
            (
                "plugin_users",
                "plugin_instance_id",
                "plugin_instances",
                "user_id",
                "users",
            ),
            (
                "plugin_groups",
                "plugin_instance_id",
                "plugin_instances",
                "group_id",
                "user_groups",
            ),
        ] {
            manager
                .create_table(
                    Table::create()
                        .table(table)
                        .col(ColumnDef::new("tenant_id").uuid().not_null())
                        .col(ColumnDef::new(owner).uuid().not_null())
                        .col(ColumnDef::new(member).uuid().not_null())
                        .primary_key(Index::create().col("tenant_id").col(owner).col(member))
                        .foreign_key(
                            ForeignKey::create()
                                .from(table, ("tenant_id", owner))
                                .to(owners, ("tenant_id", "id"))
                                .on_delete(ForeignKeyAction::Cascade),
                        )
                        .foreign_key(
                            ForeignKey::create()
                                .from(table, ("tenant_id", member))
                                .to(members, ("tenant_id", "id"))
                                .on_delete(ForeignKeyAction::Cascade),
                        )
                        .to_owned(),
                )
                .await?;
        }

        manager
            .create_index(
                Index::create()
                    .name("plugin_groups_by_group")
                    .table("plugin_groups")
                    .col("tenant_id")
                    .col("group_id")
                    .to_owned(),
            )
            .await?;

        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        for table in [
            "plugin_groups",
            "plugin_users",
            "user_group_members",
            "user_groups",
            "plugin_objects",
            "tenant_root_plugins",
            "plugin_instances",
            "pending_logins",
            "user_identities",
            "users",
            "tenants",
        ] {
            manager
                .drop_table(Table::drop().table(table).to_owned())
                .await?;
        }

        Ok(())
    }
}

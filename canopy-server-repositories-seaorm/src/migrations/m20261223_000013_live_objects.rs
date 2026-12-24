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
                    .table("live_objects")
                    .col(ColumnDef::new("tenant_id").uuid().not_null())
                    .col(ColumnDef::new("id").uuid().not_null())
                    .col(ColumnDef::new("plugin_instance_id").uuid().not_null())
                    .col(ColumnDef::new("name").text().null())
                    .col(ColumnDef::new("kind").text().not_null())
                    .col(
                        ColumnDef::new("snapshot_seq")
                            .big_integer()
                            .not_null()
                            .default(0),
                    )
                    .col(
                        ColumnDef::new("latest_seq")
                            .big_integer()
                            .not_null()
                            .default(0),
                    )
                    .col(
                        ColumnDef::new("byte_size")
                            .big_integer()
                            .not_null()
                            .default(0),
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
                        "snapshot_seq >= 0 AND latest_seq >= snapshot_seq",
                    ))
                    .check(Expr::cust("byte_size >= 0"))
                    .check(Expr::cust("name IS NULL OR LENGTH(name) > 0"))
                    .index(
                        Index::create()
                            .name("live_objects_instance_name")
                            .unique()
                            .col("tenant_id")
                            .col("plugin_instance_id")
                            .col("name"),
                    )
                    .foreign_key(
                        ForeignKey::create()
                            .from("live_objects", ("tenant_id", "plugin_instance_id"))
                            .to("plugin_instances", ("tenant_id", "id"))
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .to_owned(),
            )
            .await?;

        manager
            .create_index(
                Index::create()
                    .name("live_objects_instance_created")
                    .table("live_objects")
                    .col("tenant_id")
                    .col("plugin_instance_id")
                    .col("created_at")
                    .col("id")
                    .to_owned(),
            )
            .await?;

        manager
            .create_table(
                Table::create()
                    .table("live_object_updates")
                    .col(ColumnDef::new("tenant_id").uuid().not_null())
                    .col(ColumnDef::new("live_object_id").uuid().not_null())
                    .col(ColumnDef::new("seq").big_integer().not_null())
                    .col(ColumnDef::new("author_id").uuid().not_null())
                    .col(ColumnDef::new("update_bytes").binary().not_null())
                    .col(
                        ColumnDef::new("created_at")
                            .timestamp_with_time_zone()
                            .not_null(),
                    )
                    .primary_key(
                        Index::create()
                            .col("tenant_id")
                            .col("live_object_id")
                            .col("seq"),
                    )
                    .check(Expr::cust("seq > 0"))
                    .foreign_key(
                        ForeignKey::create()
                            .from("live_object_updates", ("tenant_id", "live_object_id"))
                            .to("live_objects", ("tenant_id", "id"))
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .to_owned(),
            )
            .await?;

        manager
            .create_table(
                Table::create()
                    .table("live_object_snapshots")
                    .col(ColumnDef::new("tenant_id").uuid().not_null())
                    .col(ColumnDef::new("live_object_id").uuid().not_null())
                    .col(ColumnDef::new("snapshot_seq").big_integer().not_null())
                    .col(ColumnDef::new("snapshot_bytes").binary().not_null())
                    .col(
                        ColumnDef::new("updated_at")
                            .timestamp_with_time_zone()
                            .not_null(),
                    )
                    .primary_key(Index::create().col("tenant_id").col("live_object_id"))
                    .check(Expr::cust("snapshot_seq >= 0"))
                    .foreign_key(
                        ForeignKey::create()
                            .from("live_object_snapshots", ("tenant_id", "live_object_id"))
                            .to("live_objects", ("tenant_id", "id"))
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .to_owned(),
            )
            .await?;

        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .drop_table(Table::drop().table("live_object_snapshots").to_owned())
            .await?;

        manager
            .drop_table(Table::drop().table("live_object_updates").to_owned())
            .await?;

        manager
            .drop_table(Table::drop().table("live_objects").to_owned())
            .await?;

        Ok(())
    }
}

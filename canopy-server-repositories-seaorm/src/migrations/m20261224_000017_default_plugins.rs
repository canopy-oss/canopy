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
                    .table("default_plugins")
                    .col(ColumnDef::new("name").text().not_null().primary_key())
                    .col(ColumnDef::new("version").text().not_null())
                    .col(ColumnDef::new("display_name").text().null())
                    .col(ColumnDef::new("description").text().null())
                    .col(ColumnDef::new("config_schema").json().null())
                    .col(ColumnDef::new("digest").text().not_null())
                    .col(
                        ColumnDef::new("synced_at")
                            .timestamp_with_time_zone()
                            .not_null(),
                    )
                    .to_owned(),
            )
            .await?;

        manager
            .create_index(
                Index::create()
                    .name("default_plugins_digest")
                    .table("default_plugins")
                    .col("digest")
                    .to_owned(),
            )
            .await?;

        manager
            .create_table(
                Table::create()
                    .table("disabled_default_plugins")
                    .col(ColumnDef::new("tenant_id").uuid().not_null())
                    .col(ColumnDef::new("name").text().not_null())
                    .col(
                        ColumnDef::new("disabled_at")
                            .timestamp_with_time_zone()
                            .not_null(),
                    )
                    .col(ColumnDef::new("disabled_by").uuid().not_null())
                    .primary_key(Index::create().col("tenant_id").col("name"))
                    .foreign_key(
                        ForeignKey::create()
                            .from("disabled_default_plugins", "tenant_id")
                            .to("tenants", "id")
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .to_owned(),
            )
            .await?;

        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .drop_table(Table::drop().table("disabled_default_plugins").to_owned())
            .await?;

        manager
            .drop_index(
                Index::drop()
                    .name("default_plugins_digest")
                    .table("default_plugins")
                    .to_owned(),
            )
            .await?;

        manager
            .drop_table(Table::drop().table("default_plugins").to_owned())
            .await
    }
}

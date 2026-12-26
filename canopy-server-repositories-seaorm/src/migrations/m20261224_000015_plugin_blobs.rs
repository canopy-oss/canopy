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
                    .table("plugin_blobs")
                    .col(ColumnDef::new("digest").text().not_null().primary_key())
                    .col(
                        ColumnDef::new("last_referenced_at")
                            .timestamp_with_time_zone()
                            .not_null(),
                    )
                    .to_owned(),
            )
            .await?;

        manager
            .create_index(
                Index::create()
                    .name("plugin_blobs_last_referenced_at")
                    .table("plugin_blobs")
                    .col("last_referenced_at")
                    .to_owned(),
            )
            .await?;

        manager
            .get_connection()
            .execute_unprepared(
                "INSERT INTO plugin_blobs (digest, last_referenced_at) \
                 SELECT digest, MAX(installed_at) FROM installed_plugins GROUP BY digest",
            )
            .await?;

        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .drop_index(
                Index::drop()
                    .name("plugin_blobs_last_referenced_at")
                    .table("plugin_blobs")
                    .to_owned(),
            )
            .await?;

        manager
            .drop_table(Table::drop().table("plugin_blobs").to_owned())
            .await
    }
}

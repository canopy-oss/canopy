use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .alter_table(
                Table::alter()
                    .table("pending_logins")
                    .add_column(ColumnDef::new("oauth_transaction_id").uuid().null())
                    .to_owned(),
            )
            .await?;

        manager
            .alter_table(
                Table::alter()
                    .table("oauth_pending_authorizations")
                    .drop_column("reviewed_session_id")
                    .to_owned(),
            )
            .await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .alter_table(
                Table::alter()
                    .table("oauth_pending_authorizations")
                    .add_column(ColumnDef::new("reviewed_session_id").uuid().null())
                    .to_owned(),
            )
            .await?;

        manager
            .alter_table(
                Table::alter()
                    .table("pending_logins")
                    .drop_column("oauth_transaction_id")
                    .to_owned(),
            )
            .await
    }
}

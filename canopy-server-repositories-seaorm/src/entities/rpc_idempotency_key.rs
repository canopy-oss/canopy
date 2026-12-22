use sea_orm::entity::prelude::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, EnumIter, DeriveActiveEnum)]
#[sea_orm(rs_type = "String", db_type = "Text")]
pub enum Status {
    #[sea_orm(string_value = "processing")]
    Processing,
    #[sea_orm(string_value = "completed")]
    Completed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, EnumIter, DeriveActiveEnum)]
#[sea_orm(rs_type = "String", db_type = "Text")]
pub enum ResponseKind {
    #[sea_orm(string_value = "ok")]
    Ok,
    #[sea_orm(string_value = "plugin_error")]
    PluginError,
}

#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "rpc_idempotency_keys")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub tenant_id: Uuid,
    #[sea_orm(primary_key, auto_increment = false)]
    pub user_id: Uuid,
    #[sea_orm(primary_key, auto_increment = false)]
    pub plugin_instance_id: Uuid,
    #[sea_orm(primary_key, auto_increment = false)]
    pub idempotency_key: String,
    pub request_hash: Vec<u8>,
    pub status: Status,
    pub lease_token: Option<Uuid>,
    pub locked_until: Option<DateTimeUtc>,
    pub response_kind: Option<ResponseKind>,
    pub response_body: Option<String>,
    pub error_code: Option<String>,
    pub error_message: Option<String>,
    pub created_at: DateTimeUtc,
    pub expires_at: DateTimeUtc,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {
    #[sea_orm(
        belongs_to = "super::user::Entity",
        from = "(Column::TenantId, Column::UserId)",
        to = "(super::user::Column::TenantId, super::user::Column::Id)",
        on_delete = "Cascade"
    )]
    User,
    #[sea_orm(
        belongs_to = "super::plugin_instance::Entity",
        from = "(Column::TenantId, Column::PluginInstanceId)",
        to = "(super::plugin_instance::Column::TenantId, super::plugin_instance::Column::Id)",
        on_delete = "Cascade"
    )]
    PluginInstance,
}

impl Related<super::user::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::User.def()
    }
}

impl Related<super::plugin_instance::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::PluginInstance.def()
    }
}

impl ActiveModelBehavior for ActiveModel {}

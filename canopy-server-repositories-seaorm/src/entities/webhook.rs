use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "webhooks")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub tenant_id: Uuid,
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: Uuid,
    pub user_id: Uuid,
    pub plugin_instance_id: Uuid,
    pub function: String,
    pub name: String,
    pub token_prefix: String,
    pub token_hash: Vec<u8>,
    pub expires_at: Option<DateTimeUtc>,
    pub last_used_at: Option<DateTimeUtc>,
    pub created_at: DateTimeUtc,
    pub created_by: Option<Uuid>,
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

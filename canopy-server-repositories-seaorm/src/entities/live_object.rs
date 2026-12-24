use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "live_objects")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub tenant_id: Uuid,
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: Uuid,
    pub plugin_instance_id: Uuid,
    pub name: Option<String>,
    pub kind: String,
    pub snapshot_seq: i64,
    pub latest_seq: i64,
    pub byte_size: i64,
    pub created_at: DateTimeUtc,
    pub updated_at: DateTimeUtc,
    pub created_by: Uuid,
    pub updated_by: Uuid,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {
    #[sea_orm(
        belongs_to = "super::plugin_instance::Entity",
        from = "(Column::TenantId, Column::PluginInstanceId)",
        to = "(super::plugin_instance::Column::TenantId, super::plugin_instance::Column::Id)"
    )]
    PluginInstance,
}

impl Related<super::plugin_instance::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::PluginInstance.def()
    }
}

impl ActiveModelBehavior for ActiveModel {}

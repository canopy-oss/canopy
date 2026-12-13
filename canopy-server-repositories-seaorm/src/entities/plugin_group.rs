use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "plugin_groups")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub tenant_id: Uuid,
    #[sea_orm(primary_key, auto_increment = false)]
    pub plugin_instance_id: Uuid,
    #[sea_orm(primary_key, auto_increment = false)]
    pub group_id: Uuid,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {
    #[sea_orm(
        belongs_to = "super::plugin_instance::Entity",
        from = "(Column::TenantId, Column::PluginInstanceId)",
        to = "(super::plugin_instance::Column::TenantId, super::plugin_instance::Column::Id)"
    )]
    PluginInstance,
    #[sea_orm(
        belongs_to = "super::user_group::Entity",
        from = "(Column::TenantId, Column::GroupId)",
        to = "(super::user_group::Column::TenantId, super::user_group::Column::Id)"
    )]
    UserGroup,
}

impl Related<super::plugin_instance::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::PluginInstance.def()
    }
}

impl Related<super::user_group::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::UserGroup.def()
    }
}

impl ActiveModelBehavior for ActiveModel {}

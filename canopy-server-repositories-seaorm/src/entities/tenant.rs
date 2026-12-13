use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "tenants")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: Uuid,
    pub slug: String,
    pub auth_config: Json,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {
    #[sea_orm(has_one = "super::tenant_root_plugin::Entity")]
    RootPlugin,
    #[sea_orm(has_many = "super::user::Entity")]
    Users,
    #[sea_orm(has_many = "super::plugin_instance::Entity")]
    PluginInstances,
    #[sea_orm(has_many = "super::user_group::Entity")]
    UserGroups,
    #[sea_orm(has_many = "super::pending_login::Entity")]
    PendingLogins,
}

impl Related<super::tenant_root_plugin::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::RootPlugin.def()
    }
}

impl Related<super::user::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::Users.def()
    }
}

impl Related<super::plugin_instance::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::PluginInstances.def()
    }
}

impl Related<super::user_group::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::UserGroups.def()
    }
}

impl Related<super::pending_login::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::PendingLogins.def()
    }
}

impl ActiveModelBehavior for ActiveModel {}

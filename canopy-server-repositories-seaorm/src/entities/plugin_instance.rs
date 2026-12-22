use sea_orm::entity::prelude::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, EnumIter, DeriveActiveEnum)]
#[sea_orm(rs_type = "String", db_type = "Text")]
pub enum AccessMode {
    #[sea_orm(string_value = "public")]
    Public,
    #[sea_orm(string_value = "inherited")]
    Inherited,
    #[sea_orm(string_value = "membership")]
    Membership,
}

#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "plugin_instances")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub tenant_id: Uuid,
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: Uuid,
    pub name: String,
    pub version: String,
    pub parent_id: Option<Uuid>,
    pub config: Json,
    pub metadata: Json,
    pub access_mode: AccessMode,
    pub created_at: DateTimeUtc,
    pub updated_at: DateTimeUtc,
    pub created_by: Uuid,
    pub updated_by: Uuid,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {
    #[sea_orm(
        belongs_to = "super::tenant::Entity",
        from = "Column::TenantId",
        to = "super::tenant::Column::Id"
    )]
    Tenant,
    #[sea_orm(
        belongs_to = "Entity",
        from = "(Column::TenantId, Column::ParentId)",
        to = "(Column::TenantId, Column::Id)"
    )]
    Parent,
    #[sea_orm(has_many = "super::plugin_object::Entity")]
    Objects,
    #[sea_orm(has_many = "super::plugin_user::Entity")]
    UserGrants,
    #[sea_orm(has_many = "super::plugin_group::Entity")]
    GroupGrants,
    #[sea_orm(has_many = "super::webhook::Entity")]
    Webhooks,
}

impl Related<super::tenant::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::Tenant.def()
    }
}

impl Related<super::plugin_object::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::Objects.def()
    }
}

impl Related<super::plugin_user::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::UserGrants.def()
    }
}

impl Related<super::plugin_group::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::GroupGrants.def()
    }
}

impl Related<super::webhook::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::Webhooks.def()
    }
}

impl ActiveModelBehavior for ActiveModel {}

use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "oauth_pending_authorizations")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: Uuid,
    pub client_id: String,
    pub client_name: String,
    pub redirect_uri: String,
    pub redirect_uri_was_explicit: bool,
    pub state: Option<String>,
    pub code_challenge: String,
    pub resource: String,
    pub scopes: Json,
    pub browser_binding_hash: String,
    pub requested_tenant_slug: Option<String>,
    pub reviewed_tenant_id: Option<Uuid>,
    pub reviewed_user_id: Option<Uuid>,
    pub created_at: DateTimeUtc,
    pub expires_at: DateTimeUtc,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}

//! Seeds the development tenant, Alice as owner, and workspace plugin instance.

use std::path::PathBuf;

use canopy_server_repositories::tenant::{AuthConfig, TenantOidcConfig};
use canopy_server_repositories_seaorm::{
    connect,
    entities::{plugin_instance, tenant, tenant_root_plugin, user},
    migrate,
};
use chrono::Utc;
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, Set, TransactionTrait};
use serde_json::json;
use uuid::Uuid;

const DEV_TENANT_ID: Uuid = Uuid::from_u128(1);
const DEV_WORKSPACE_INSTANCE_ID: Uuid = Uuid::from_u128(0x100);
const DEV_ALICE_ID: Uuid = Uuid::from_u128(0x102);

fn resolve_database_url() -> anyhow::Result<String> {
    if let Some(url) = std::env::var("CANOPY_SERVER_DATABASE__URL")
        .ok()
        .filter(|value| !value.is_empty())
        .or_else(|| {
            std::env::var("CANOPY_SERVER_DATABASE_URL")
                .ok()
                .filter(|value| !value.is_empty())
        })
    {
        return Ok(url);
    }

    let data_dir = std::env::var_os("CANOPY_SERVER_DATA_DIR")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| dirs::data_local_dir().map(|dir| dir.join("canopy/server")))
        .ok_or_else(|| {
            anyhow::anyhow!(
                "resolve Canopy server data directory (set CANOPY_SERVER_DATA_DIR or CANOPY_SERVER_DATABASE__URL)"
            )
        })?;

    Ok(format!("sqlite://{}", data_dir.join("canopy.db").display()))
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let url = resolve_database_url()?;

    let pool = connect(&url).await?;

    migrate(&pool).await?;

    let auth = AuthConfig::Oidc(TenantOidcConfig {
        issuer_url: "http://localhost:8080/realms/canopy-dev".into(),
        client_id: "canopy-web".into(),
        client_secret: "canopy-dev-client-secret".into(),
        redirect_uri: "http://localhost:3000/api/auth/callback".into(),
        max_age_seconds: None,
    });

    let tx = pool.begin().await?;
    let now = Utc::now();

    let config = json!({
        "plugins": [{ "name": "canopy/todo", "version": "1.0.0", "label": "Todo List" }]
    });

    let tenant = tenant::Model {
        id: DEV_TENANT_ID,
        slug: "acme".into(),
        auth_config: serde_json::to_value(auth)?,
    };

    tenant::Entity::insert(tenant::ActiveModel::from(tenant))
        .on_conflict_do_nothing()
        .exec(&tx)
        .await?;

    let email = "alice@example.test";

    let existing = user::Entity::find()
        .filter(user::Column::TenantId.eq(DEV_TENANT_ID))
        .filter(user::Column::EmailKey.eq(email))
        .one(&tx)
        .await?;

    let alice = match existing {
        Some(user) if user.role == user::Role::Owner => user,
        Some(user) => {
            let revision = user.revision + 1;
            let mut changes = user::ActiveModel::from(user);
            changes.role = Set(user::Role::Owner);
            changes.revision = Set(revision);

            user::Entity::update(changes).exec(&tx).await?
        }
        None => {
            let user = user::Model {
                tenant_id: DEV_TENANT_ID,
                id: DEV_ALICE_ID,
                kind: user::Kind::Human,
                status: user::Status::Active,
                role: user::Role::Owner,
                revision: 1,
                display_name: "Alice Developer".into(),
                email: Some(email.into()),
                email_key: Some(email.into()),
                email_verified: true,
                description: None,
                system_prompt: None,
                agent_transport: None,
                created_by: None,
                created_at: now,
                profile_synced_at: now,
            };

            user::Entity::insert(user::ActiveModel::from(user))
                .exec_with_returning(&tx)
                .await?
        }
    };

    let instance = plugin_instance::Model {
        access_mode: plugin_instance::AccessMode::Public,
        tenant_id: DEV_TENANT_ID,
        id: DEV_WORKSPACE_INSTANCE_ID,
        name: "canopy/workspace".into(),
        version: "1.0.0".into(),
        config,
        metadata: json!({}),
        parent_id: None,
        created_at: now,
        updated_at: now,
        created_by: alice.id,
        updated_by: alice.id,
    };

    plugin_instance::Entity::insert(plugin_instance::ActiveModel::from(instance))
        .on_conflict_do_nothing()
        .exec(&tx)
        .await?;

    let root = tenant_root_plugin::Model {
        tenant_id: DEV_TENANT_ID,
        plugin_instance_id: DEV_WORKSPACE_INSTANCE_ID,
    };

    tenant_root_plugin::Entity::insert(tenant_root_plugin::ActiveModel::from(root))
        .on_conflict_do_nothing()
        .exec(&tx)
        .await?;

    tx.commit().await?;

    println!("Seeded development tenant `acme`.");

    Ok(())
}

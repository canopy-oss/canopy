use canopy_server_repositories::{
    plugin::{JsonObject, NewPluginInstance},
    tenant::{AuthConfig, NewTenant, TenantRepository},
};
use sea_orm::ConnectionTrait;
use sea_orm_migration::{MigratorTrait, SchemaManager};
use uuid::Uuid;

use super::{Migrator, migrate, validate};
use crate::{SeaOrmTenantRepository, connect};

#[tokio::test]
async fn validation_does_not_initialize_a_database() {
    let db = connect("sqlite::memory:").await.unwrap();

    assert!(validate(&db).await.is_err());

    let manager = SchemaManager::new(&db);

    assert!(!manager.has_table("seaql_migrations").await.unwrap());
    assert!(!manager.has_table("tenants").await.unwrap());
}

#[tokio::test]
async fn migrations_preserve_data_across_reopens() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("nested/canopy.db");
    let url = format!("sqlite://{}", path.display());
    let db = connect(&url).await.unwrap();

    migrate(&db).await.unwrap();

    let mut tx = SeaOrmTenantRepository::new(db.clone())
        .begin_create(NewTenant {
            slug: "acme".parse().unwrap(),
            auth: AuthConfig::Disabled,
        })
        .await
        .unwrap();

    tx.set_root_plugin_instance(
        Uuid::nil().into(),
        NewPluginInstance {
            plugin: "@canopy/plugin-workspace".parse().unwrap(),
            parent: None,
            config: JsonObject::new(),
            metadata: JsonObject::new(),
        },
    )
    .await
    .unwrap();

    let tenant = tx.commit().await.unwrap();

    db.close().await.unwrap();

    let db = connect(&url).await.unwrap();

    migrate(&db).await.unwrap();
    db.close().await.unwrap();

    let db = connect(&format!("{url}?mode=ro")).await.unwrap();

    validate(&db).await.unwrap();

    let saved = SeaOrmTenantRepository::new(db)
        .get(tenant.id)
        .await
        .unwrap()
        .unwrap();

    assert_eq!(saved.slug, tenant.slug);
}

#[tokio::test]
async fn rollback_and_reapply() {
    let db = connect("sqlite::memory:").await.unwrap();

    migrate(&db).await.unwrap();
    Migrator::down(&db, None).await.unwrap();

    assert!(validate(&db).await.is_err());

    migrate(&db).await.unwrap();
    validate(&db).await.unwrap();
}

#[tokio::test]
async fn failed_migration_preserves_existing_schema_and_rolls_back_new_tables() {
    let db = connect("sqlite::memory:").await.unwrap();

    db.execute_unprepared("CREATE TABLE users (sentinel TEXT NOT NULL)")
        .await
        .unwrap();

    assert!(migrate(&db).await.is_err());
    assert!(validate(&db).await.is_err());

    let manager = SchemaManager::new(&db);

    assert!(manager.has_column("users", "sentinel").await.unwrap());
    assert!(!manager.has_table("tenants").await.unwrap());

    db.execute_unprepared("DROP TABLE users").await.unwrap();

    migrate(&db).await.unwrap();
    validate(&db).await.unwrap();
}

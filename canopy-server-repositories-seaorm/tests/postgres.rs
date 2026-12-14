mod common;

use std::time::Duration;

use canopy_server_repositories::{plugin::PluginInstanceId, tenant::TenantId};
use canopy_server_repositories_seaorm::{SeaOrmPluginRepository, connect, migrate};
use sea_orm::DatabaseConnection as Db;
use testcontainers::{
    ContainerAsync, GenericImage, ImageExt, core::IntoContainerPort, runners::AsyncRunner,
};
use tokio::time::{sleep, timeout};
use uuid::Uuid;

async fn postgres_fixture() -> (Db, ContainerAsync<GenericImage>) {
    let container = GenericImage::new("postgres", "17-alpine")
        .with_exposed_port(5432.tcp())
        .with_env_var("POSTGRES_USER", "canopy")
        .with_env_var("POSTGRES_PASSWORD", "canopy")
        .with_env_var("POSTGRES_DB", "canopy")
        .start()
        .await
        .expect("start PostgreSQL container (requires a running Docker daemon)");

    let host = container.get_host().await.unwrap();
    let port = container.get_host_port_ipv4(5432.tcp()).await.unwrap();
    let url = format!("postgresql://canopy:canopy@{host}:{port}/canopy");

    let db = timeout(Duration::from_secs(30), async {
        loop {
            if let Ok(db) = connect(&url).await {
                break db;
            }

            sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("PostgreSQL startup timed out");

    migrate(&db).await.unwrap();

    (db, container)
}

#[tokio::test]
#[ignore = "requires Docker daemon for PostgreSQL container"]
async fn postgres_full_repository_contract() {
    let (db, _container) = postgres_fixture().await;
    let repo = SeaOrmPluginRepository::new(db.clone());
    let tenant_id = TenantId::from(Uuid::new_v4());
    let other_tenant_id = TenantId::from(Uuid::new_v4());
    let instance_id = PluginInstanceId::from(Uuid::new_v4());

    common::seed_instance(&db, tenant_id, instance_id).await;
    common::seed_instance(&db, other_tenant_id, instance_id).await;

    common::put_and_get(&repo, tenant_id, instance_id).await;
    common::put_updates_existing(&repo, tenant_id, instance_id).await;
    common::query_collection(&repo, tenant_id, instance_id).await;
    common::query_range_filter(&repo, tenant_id, instance_id).await;
    common::object_pages(&repo, tenant_id, instance_id).await;
    common::concurrent_upserts(&repo, tenant_id, instance_id).await;
    common::unicode_range_order(&repo, tenant_id, instance_id).await;
    common::delete(&repo, tenant_id, instance_id).await;
    common::tenant_isolation(&repo, tenant_id, other_tenant_id, instance_id).await;

    common::suite::migrations_are_idempotent(&db).await;
    common::suite::plugin_access(&db).await;
    common::suite::child_pages(&db).await;
    common::suite::access_cascades(&db).await;
    common::suite::tenant_crud_and_slug_uniqueness(&db).await;
    common::suite::user_crud_identities_and_tenant_isolation(&db).await;
    common::suite::user_transactions_commit_and_rollback(&db).await;
    common::suite::pending_login_create_and_consume_once(&db).await;
    common::suite::plugin_instances_cascade_and_transactions(&db).await;
    common::suite::instance_config_and_metadata_patches(&db).await;
    common::suite::actor_metadata_and_dropped_transactions(&db).await;
    common::suite::foreign_keys_and_direct_cascades(&db).await;
    common::suite::oauth_repository_contract(&db).await;
}

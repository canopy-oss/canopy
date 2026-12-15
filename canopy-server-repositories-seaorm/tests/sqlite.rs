mod common;

use canopy_server_repositories::{plugin::PluginInstanceId, tenant::TenantId};
#[cfg(feature = "oauth-as")]
use canopy_server_repositories_seaorm::SeaOrmOAuthRepository;
use canopy_server_repositories_seaorm::{SeaOrmPluginRepository, connect, migrate};
#[cfg(feature = "oauth-as")]
use oauth_as::storage_conformance::StorageConformance;
use sea_orm::DatabaseConnection as Db;
use uuid::Uuid;

async fn sqlite_db() -> Db {
    let db = connect("sqlite::memory:").await.unwrap();

    migrate(&db).await.unwrap();

    db
}

macro_rules! object_contract_tests {
    ($($case:ident),+ $(,)?) => { $(
        #[tokio::test]
        async fn $case() {
            let db = sqlite_db().await;
            let repo = SeaOrmPluginRepository::new(db.clone());
            let tenant_id = TenantId::from(Uuid::new_v4());
            let instance_id = PluginInstanceId::from(Uuid::new_v4());

            common::seed_instance(&db, tenant_id, instance_id).await;

            common::$case(&repo, tenant_id, instance_id).await;
        }
    )+ };
}

object_contract_tests!(
    put_and_get,
    put_updates_existing,
    query_collection,
    query_range_filter,
    object_pages,
    concurrent_upserts,
    unicode_range_order,
    delete
);

#[tokio::test]
async fn object_tenant_isolation() {
    let db = sqlite_db().await;
    let repo = SeaOrmPluginRepository::new(db.clone());
    let tenant_id = TenantId::from(Uuid::new_v4());
    let other_tenant_id = TenantId::from(Uuid::new_v4());
    let instance_id = PluginInstanceId::from(Uuid::new_v4());

    common::seed_instance(&db, tenant_id, instance_id).await;
    common::seed_instance(&db, other_tenant_id, instance_id).await;

    common::tenant_isolation(&repo, tenant_id, other_tenant_id, instance_id).await;
}

#[tokio::test]
async fn migrations_are_idempotent() {
    let db = sqlite_db().await;
    common::suite::migrations_are_idempotent(&db).await;
}

#[tokio::test]
async fn tenant_crud_and_slug_uniqueness() {
    let db = sqlite_db().await;
    common::suite::tenant_crud_and_slug_uniqueness(&db).await;
}

#[tokio::test]
async fn user_crud_identities_and_tenant_isolation() {
    let db = sqlite_db().await;
    common::suite::user_crud_identities_and_tenant_isolation(&db).await;
}

#[tokio::test]
async fn user_transactions_commit_and_rollback() {
    let db = sqlite_db().await;
    common::suite::user_transactions_commit_and_rollback(&db).await;
}

#[tokio::test]
async fn pending_login_create_and_consume_once() {
    let db = sqlite_db().await;
    common::suite::pending_login_create_and_consume_once(&db).await;
}

#[tokio::test]
async fn plugin_instances_cascade_and_transactions() {
    let db = sqlite_db().await;
    common::suite::plugin_instances_cascade_and_transactions(&db).await;
}

#[tokio::test]
async fn instance_config_and_metadata_patches() {
    let db = sqlite_db().await;

    common::suite::instance_config_and_metadata_patches(&db).await;
}

#[tokio::test]
async fn actor_metadata_and_dropped_transactions() {
    let db = sqlite_db().await;

    common::suite::actor_metadata_and_dropped_transactions(&db).await;
}

#[tokio::test]
async fn foreign_keys_and_direct_cascades() {
    let db = sqlite_db().await;

    common::suite::foreign_keys_and_direct_cascades(&db).await;
}

#[tokio::test]
async fn plugin_access() {
    let db = sqlite_db().await;

    common::suite::plugin_access(&db).await;
}

#[tokio::test]
async fn child_pages() {
    let db = sqlite_db().await;

    common::suite::child_pages(&db).await;
}

#[tokio::test]
async fn access_cascades() {
    let db = sqlite_db().await;

    common::suite::access_cascades(&db).await;
}

#[tokio::test]
async fn oauth_repository_contract() {
    let db = sqlite_db().await;

    common::suite::oauth_repository_contract(&db).await;
}

#[cfg(feature = "oauth-as")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn oauth_as_storage_conformance() {
    let violations =
        StorageConformance::new(|| async { SeaOrmOAuthRepository::new(sqlite_db().await) })
            .with_spawn(|task| {
                tokio::spawn(task);
            })
            .run()
            .await;

    assert!(violations.is_empty(), "{violations:#?}");
}

#[tokio::test]
async fn sessions() {
    let db = sqlite_db().await;

    common::suite::sessions(&db).await;
}

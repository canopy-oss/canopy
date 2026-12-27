mod common;

use std::time::Duration;

use canopy_server_repositories::{plugin::PluginInstanceId, tenant::TenantId};
#[cfg(feature = "oauth-as")]
use canopy_server_repositories_seaorm::SeaOrmOAuthRepository;
use canopy_server_repositories_seaorm::{SeaOrmPluginRepository, connect, migrate};
#[cfg(feature = "oauth-as")]
use oauth_as::storage_conformance::StorageConformance;
use sea_orm::{ConnectionTrait, DatabaseConnection as Db};
use testcontainers::{
    ContainerAsync, GenericImage, ImageExt, core::IntoContainerPort, runners::AsyncRunner,
};
use tokio::time::{sleep, timeout};
use uuid::Uuid;

struct PostgresServer {
    admin_db: Db,
    base_url: String,
    _container: ContainerAsync<GenericImage>,
}

impl PostgresServer {
    async fn start() -> Self {
        let container = GenericImage::new("postgres", "17-alpine")
            .with_exposed_port(5432.tcp())
            .with_env_var("POSTGRES_USER", "canopy")
            .with_env_var("POSTGRES_PASSWORD", "canopy")
            .with_env_var("POSTGRES_DB", "postgres")
            .start()
            .await
            .expect("start PostgreSQL container (requires a running Docker daemon)");

        let host = container.get_host().await.unwrap();
        let port = container.get_host_port_ipv4(5432.tcp()).await.unwrap();
        let base_url = format!("postgresql://canopy:canopy@{host}:{port}");
        let admin_url = format!("{base_url}/postgres");

        let admin_db = timeout(Duration::from_secs(30), async {
            loop {
                if let Ok(db) = connect(&admin_url).await {
                    break db;
                }

                sleep(Duration::from_millis(100)).await;
            }
        })
        .await
        .expect("PostgreSQL startup timed out");

        admin_db
            .execute_unprepared("CREATE DATABASE \"canopy_template\"")
            .await
            .unwrap();

        let template_db = connect(&format!("{base_url}/canopy_template"))
            .await
            .unwrap();

        migrate(&template_db).await.unwrap();
        template_db.close().await.unwrap();

        admin_db
            .execute_unprepared(
                "SELECT pg_terminate_backend(pid) FROM pg_stat_activity \
                 WHERE datname = 'canopy_template' AND pid <> pg_backend_pid()",
            )
            .await
            .unwrap();

        Self {
            admin_db,
            base_url,
            _container: container,
        }
    }

    async fn isolated_db(&self, name: &str) -> Db {
        let create_sql = format!("CREATE DATABASE \"{name}\" TEMPLATE \"canopy_template\"");
        let mut last_err = None;

        let created = timeout(Duration::from_secs(5), async {
            loop {
                match self.admin_db.execute_unprepared(&create_sql).await {
                    Ok(_) => break,
                    Err(err) => {
                        last_err = Some(err);
                        sleep(Duration::from_millis(25)).await;
                    }
                }
            }
        })
        .await;

        assert!(
            created.is_ok(),
            "failed to create isolated database {name}: {last_err:?}"
        );

        connect(&format!("{}/{name}", self.base_url)).await.unwrap()
    }
}

#[tokio::test]
#[ignore = "requires Docker daemon for PostgreSQL container"]
async fn postgres_full_repository_contract() {
    let pg = PostgresServer::start().await;

    {
        let db = pg.isolated_db("plugin_objects").await;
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
        db.close().await.unwrap();
    }

    macro_rules! run_suite {
        ($name:ident) => {{
            let db = pg.isolated_db(stringify!($name)).await;
            common::suite::$name(&db).await;
            db.close().await.unwrap();
        }};
    }

    run_suite!(migrations_are_idempotent);
    run_suite!(sessions);
    run_suite!(plugin_access);
    run_suite!(child_pages);
    run_suite!(access_cascades);
    run_suite!(tenant_crud_and_slug_uniqueness);
    run_suite!(user_crud_identities_and_tenant_isolation);
    run_suite!(user_transactions_commit_and_rollback);
    run_suite!(pending_login_create_and_consume_once);
    run_suite!(plugin_instances_cascade_and_transactions);
    run_suite!(instance_config_and_metadata_patches);
    run_suite!(actor_metadata_and_dropped_transactions);
    run_suite!(foreign_keys_and_direct_cascades);
    run_suite!(oauth_repository_contract);
    run_suite!(agent_users_crud_and_cascade);
    run_suite!(acp_sessions_atomic_claim_and_isolation);
    run_suite!(rpc_idempotency_keys_lifecycle_and_isolation);
    run_suite!(live_objects_contract);
    run_suite!(installed_plugins_contract);
    run_suite!(passkeys_contract);
    run_suite!(tasks_queue_fifo_leasing_and_cleanup);
}

#[cfg(feature = "oauth-as")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires Docker daemon for PostgreSQL container"]
async fn postgres_oauth_as_storage_conformance() {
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

    let violations = StorageConformance::new(|| {
        let db = db.clone();

        async move {
            for table in [
                "oauth_revocation_barriers",
                "oauth_consents",
                "oauth_refresh_tokens",
                "oauth_access_tokens",
                "oauth_authorization_codes",
                "oauth_device_grants",
                "oauth_clients",
            ] {
                db.execute_unprepared(&format!("TRUNCATE TABLE {table}"))
                    .await
                    .unwrap();
            }

            SeaOrmOAuthRepository::new(db)
        }
    })
    .with_spawn(|task| {
        tokio::spawn(task);
    })
    .run()
    .await;

    assert!(violations.is_empty(), "{violations:#?}");
}

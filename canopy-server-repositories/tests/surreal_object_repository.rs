mod common;

use std::time::Duration;

use canopy_server_repositories::{
    plugin::PluginInstanceId,
    surreal_db::{Config, SurrealClientPool, plugin::SurrealPluginRepository},
    tenant::TenantId,
};
use surrealdb::{
    Surreal,
    engine::remote::ws::{Client, Ws},
};
use testcontainers::{
    ContainerAsync, GenericImage, ImageExt, core::IntoContainerPort, runners::AsyncRunner,
};
use tokio::time::{sleep, timeout};
use uuid::Uuid;

type RemoteDb = Surreal<Client>;

async fn fixture() -> (
    SurrealPluginRepository,
    TenantId,
    TenantId,
    ContainerAsync<GenericImage>,
) {
    let tenant_id = TenantId::from(Uuid::new_v4());
    let other_tenant_id = TenantId::from(Uuid::new_v4());
    let container = GenericImage::new("surrealdb/surrealdb", "v3.2.4")
        .with_exposed_port(8000.tcp())
        .with_cmd([
            "start",
            "--bind",
            "0.0.0.0:8000",
            "--unauthenticated",
            "--no-banner",
            "memory",
        ])
        .start()
        .await
        .expect("start SurrealDB container (requires a running Docker daemon)");

    let host = container.get_host().await.unwrap();
    let port = container.get_host_port_ipv4(8000.tcp()).await.unwrap();
    let address = format!("{host}:{port}");

    let db: RemoteDb = timeout(Duration::from_secs(30), async {
        loop {
            if let Ok(db) = Surreal::new::<Ws>(&address).await {
                break db;
            }

            sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("SurrealDB RPC startup timed out");

    let client = SurrealClientPool::new(
        db,
        Config {
            max_capacity: 100,
            idle_time: Duration::from_secs(60),
        },
    );

    for tenant_id in [tenant_id, other_tenant_id] {
        client
            .client(&tenant_id.to_string(), "app")
            .await
            .unwrap()
            .query(include_str!("../src/surreal_db/init.surql"))
            .await
            .unwrap()
            .check()
            .expect("initialize tenant schema");
    }

    let repo = SurrealPluginRepository::new(client);

    (repo, tenant_id, other_tenant_id, container)
}

macro_rules! contract_tests {
    ($($case:ident),+ $(,)?) => { $(
        #[tokio::test]
        async fn $case() {
            let (repo, tenant_id, _other_tenant_id, _container) = fixture().await;
            let instance_id = PluginInstanceId::from(Uuid::new_v4());

            timeout(Duration::from_secs(30), common::$case(&repo, tenant_id, instance_id))
                .await
                .expect("repository contract test timed out");
        }
    )+ };
}

contract_tests!(
    put_and_get,
    put_existing_errors,
    query_collection,
    query_range_filter,
    delete
);

#[tokio::test]
async fn tenant_isolation() {
    let (repo, tenant_id, other_tenant_id, _container) = fixture().await;
    let instance_id = PluginInstanceId::from(Uuid::new_v4());

    timeout(
        Duration::from_secs(30),
        common::tenant_isolation(&repo, tenant_id, other_tenant_id, instance_id),
    )
    .await
    .expect("tenant isolation test timed out");
}

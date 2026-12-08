mod common;

use std::time::Duration;

use canopy_server_repositories::object_store::Key;
use canopy_server_repositories::surreal_db::object_store::SurrealObjectRepository;
use canopy_server_repositories::surreal_db::{Config, SurrealClientPool};
use surrealdb::{
    Surreal,
    engine::remote::ws::{Client, Ws},
};
use testcontainers::{
    ContainerAsync, GenericImage, ImageExt, core::IntoContainerPort, runners::AsyncRunner,
};
use tokio::time::{sleep, timeout};

type RemoteDb = Surreal<Client>;

const TENANT_ID: &str = "repository_tests";
const OTHER_TENANT_ID: &str = "other_repository_tests";

async fn fixture() -> (SurrealObjectRepository, ContainerAsync<GenericImage>) {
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

    // A successful WebSocket connection verifies RPC readiness, not just that
    // the container has started or its port has been assigned.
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
    for tenant_id in [TENANT_ID, OTHER_TENANT_ID] {
        client
            .client(tenant_id, "app")
            .await
            .unwrap()
            .query(include_str!("../src/surreal_db/init.surql"))
            .await
            .unwrap()
            .check()
            .expect("initialize tenant schema");
    }
    let repo = SurrealObjectRepository::new(client);

    (repo, container)
}

// Registers the backend-independent contract cases. Other adapters need only
// their own fixture and can reuse the functions in common.
macro_rules! contract_tests {
    ($($case:ident),+ $(,)?) => { $(
        #[tokio::test]
        async fn $case() {
            let (repo, _container) = fixture().await;

            timeout(Duration::from_secs(30), common::$case(&repo, TENANT_ID))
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
    let (repo, _container) = fixture().await;

    timeout(
        Duration::from_secs(30),
        common::tenant_isolation(&repo, TENANT_ID, OTHER_TENANT_ID),
    )
    .await
    .expect("tenant isolation test timed out");
}

#[test]
fn key_segments() {
    let key = Key::from("a:b:c".to_string());
    assert_eq!(key.to_string(), "a:b:c");

    let pushed = Key::new("a".to_string())
        .push("b".to_string())
        .push("c".to_string());
    assert_eq!(pushed, key);
}

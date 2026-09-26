mod common;

use canopy_server_repositories::surreal_db::SurrealObjectRepository;
use std::time::Duration;
use surrealdb::{Surreal, engine::remote::ws::Ws};
use testcontainers::{
    ContainerAsync, GenericImage, ImageExt, core::IntoContainerPort, runners::AsyncRunner,
};
use tokio::time::{sleep, timeout};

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
    let db = timeout(Duration::from_secs(30), async {
        loop {
            if let Ok(db) = Surreal::new::<Ws>(&address).await {
                break db;
            }

            sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("SurrealDB RPC startup timed out");

    db.use_ns("repository_tests")
        .use_db("objects")
        .await
        .unwrap();

    (
        SurrealObjectRepository::connect(db).await.unwrap(),
        container,
    )
}

// Register the same generic contract cases for this backend. Other adapters
// need only their own fixture and can call the functions in common directly.
macro_rules! contract_tests {
    ($($case:ident),+ $(,)?) => { $(
        #[tokio::test]
        async fn $case() {
            let (repo, _container) = fixture().await;

            timeout(Duration::from_secs(30), common::$case(&repo))
                .await.expect("repository contract test timed out");
        }
    )+ };
}

contract_tests!(
    empty_scope,
    store_and_fetch,
    scope_isolation,
    edit_existing,
    edit_missing,
    live_changes
);

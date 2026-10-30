mod common;

use std::{sync::Arc, time::Duration};

use canopy_server_repositories::object_store::{Action, Key, Object, ObjectRepository, Put};
use canopy_server_repositories::surreal_db::object_store::{
    SurrealObject, SurrealObjectRepository,
};
use canopy_server_repositories::surreal_db::{Config, SurrealClientPool};
use serde_json::json;
use surrealdb::{
    Surreal,
    engine::remote::ws::{Client, Ws},
    types::RecordId,
};
use testcontainers::{
    ContainerAsync, GenericImage, ImageExt, core::IntoContainerPort, runners::AsyncRunner,
};
use tokio::time::{sleep, timeout};

type RemoteDb = Surreal<Client>;

const TENANT_ID: &str = "repository_tests";
const OTHER_TENANT_ID: &str = "other_repository_tests";

async fn fixture() -> (
    SurrealObjectRepository,
    Arc<RemoteDb>,
    ContainerAsync<GenericImage>,
) {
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
    let db = Arc::clone(&client.client(TENANT_ID, "app").await.unwrap());

    // The repository keeps one handle; the raw handle lets tests perform
    // writes the trait does not express.
    let repo = SurrealObjectRepository::new(client);

    (repo, db, container)
}

// Registers the backend-independent contract cases. Other adapters need only
// their own fixture and can reuse the functions in common.
macro_rules! contract_tests {
    ($($case:ident),+ $(,)?) => { $(
        #[tokio::test]
        async fn $case() {
            let (repo, _db, _container) = fixture().await;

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
    delete,
    live_changes
);

#[tokio::test]
async fn tenant_isolation() {
    let (repo, _db, _container) = fixture().await;

    timeout(
        Duration::from_secs(30),
        common::tenant_isolation(&repo, TENANT_ID, OTHER_TENANT_ID),
    )
    .await
    .expect("tenant isolation test timed out");
}

/// `put` is insert-only, so a `Modify` can only come from a write outside the
/// trait (another service, a migration, an admin tool). Drive a partial update
/// through the raw client and verify the Update → Modify mapping.
#[tokio::test]
async fn live_modify_from_external_update() {
    let (repo, db, _container) = fixture().await;

    let key = common::composite_key(common::collection_key(), Some(common::range_key()));
    let stored = ObjectRepository::put(
        &repo,
        TENANT_ID,
        Put {
            key: key.clone(),
            value: json!({"state": "before"}),
        },
    )
    .await
    .unwrap();

    let mut stream = ObjectRepository::live_query(
        &repo,
        TENANT_ID,
        common::query(stored.key.collection_key.clone(), None),
    )
    .await
    .unwrap();

    let mut results = db
        .query("UPDATE $record SET value = $value")
        .bind(("record", RecordId::from(key)))
        .bind(("value", json!({"state": "after"})))
        .await
        .expect("partial update through the raw client failed");

    let updated: Vec<SurrealObject> = results.take(0).expect("UPDATE returned no record");
    let expected: Object = updated
        .into_iter()
        .next()
        .expect("UPDATE returned no record")
        .into();

    assert_eq!(
        expected.created_at, stored.created_at,
        "created_at must survive an update"
    );
    assert!(
        expected.updated_at.unwrap() > stored.updated_at.unwrap(),
        "updated_at must move forward"
    );

    let event = common::next_event(&mut stream, "modify").await;
    assert!(matches!(event.action, Action::Modify));
    common::assert_object(&event.object, &expected);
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

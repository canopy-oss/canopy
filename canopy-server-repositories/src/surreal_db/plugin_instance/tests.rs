use std::{sync::Arc, time::Duration};

use canopy_plugin_registry::PluginIdentity;
use surrealdb::{
    Surreal,
    engine::remote::ws::{Client, Ws},
};
use testcontainers::{
    ContainerAsync, GenericImage, ImageExt, core::IntoContainerPort, runners::AsyncRunner,
};
use tokio::time::{sleep, timeout};
use uuid::Uuid;

use crate::{
    plugin_instance::{NewPluginInstance, PluginInstanceId, PluginInstanceRepository},
    surreal_db::{Config, SurrealClientPool, plugin_instance::SurrealPluginInstanceRepository},
    tenant::TenantId,
};

type RemoteDb = Surreal<Client>;

async fn fixture() -> (
    SurrealPluginInstanceRepository,
    Arc<RemoteDb>,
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
    for tenant_id in [tenant_id, other_tenant_id] {
        client
            .client(&tenant_id.to_string(), "app")
            .await
            .unwrap()
            .query(include_str!("../init.surql"))
            .await
            .unwrap()
            .check()
            .expect("initialize tenant schema");
    }
    let db = Arc::clone(&client.client(&tenant_id.to_string(), "app").await.unwrap());

    // The repository keeps one handle; the raw handle lets tests perform
    // writes the trait does not express.
    let repo = SurrealPluginInstanceRepository::new(client);

    (repo, db, tenant_id, other_tenant_id, container)
}

#[test]
fn plugin_instance_id_round_trip() {
    use surrealdb::types::{RecordId, SurrealValue};

    let uuid = Uuid::new_v4();
    let id = PluginInstanceId::from(uuid);
    assert_eq!(Uuid::from(id), uuid);
    assert_eq!(id.to_string().parse::<PluginInstanceId>().unwrap(), id);
    assert_eq!(
        serde_json::to_value(id).unwrap(),
        serde_json::json!(uuid.to_string())
    );
    assert_eq!(
        serde_json::from_value::<PluginInstanceId>(serde_json::json!(uuid.to_string())).unwrap(),
        id
    );
    assert!("invalid".parse::<PluginInstanceId>().is_err());
    assert!(serde_json::from_value::<PluginInstanceId>(serde_json::json!("invalid")).is_err());
    assert_eq!(PluginInstanceId::from_value(id.into_value()).unwrap(), id);
    assert!(PluginInstanceId::from_value(TenantId::from(uuid).into_value()).is_err());
    assert!(
        PluginInstanceId::from_value(
            RecordId::new("plugin_instance", uuid.to_string()).into_value()
        )
        .is_err()
    );
}

#[tokio::test]
async fn crud_and_tenant_isolation() {
    let (repo, _db, tenant, other_tenant, _container) = fixture().await;

    let repo: &dyn PluginInstanceRepository = &repo;

    let parent = repo
        .create(
            tenant,
            NewPluginInstance {
                plugin: PluginIdentity {
                    name: "example/parent".parse().unwrap(),
                    version: "v1".parse().unwrap(),
                },
                parent: None,
                config: serde_json::json!({}),
            },
        )
        .await
        .unwrap();

    let plugin = PluginIdentity {
        name: "example/plugin".parse().unwrap(),
        version: "v1".parse().unwrap(),
    };

    for config in [
        serde_json::json!({"nested": {"enabled": true}, "values": [1, null, "x"]}),
        serde_json::json!([1, "two"]),
        serde_json::json!("scalar"),
        serde_json::Value::Null,
    ] {
        for parent in [None, Some(parent.id)] {
            let created = repo
                .create(
                    tenant,
                    NewPluginInstance {
                        plugin: plugin.clone(),
                        parent,
                        config: config.clone(),
                    },
                )
                .await
                .unwrap();

            assert!(!Uuid::from(created.id).is_nil());
            assert_eq!(created.identity, plugin);
            assert_eq!(created.config, config);
            assert_eq!(created.parent, parent);
            assert!(created.updated_at >= created.created_at);

            let fetched = repo.get(tenant, created.id).await.unwrap().unwrap();

            assert_eq!(
                serde_json::to_value(&fetched).unwrap(),
                serde_json::to_value(&created).unwrap()
            );

            assert!(repo.get(other_tenant, created.id).await.unwrap().is_none());

            assert!(
                repo.delete(other_tenant, created.id)
                    .await
                    .unwrap()
                    .is_none()
            );

            let deleted = repo.delete(tenant, created.id).await.unwrap().unwrap();

            assert_eq!(
                serde_json::to_value(&deleted).unwrap(),
                serde_json::to_value(&created).unwrap()
            );

            assert!(repo.get(tenant, created.id).await.unwrap().is_none());
            assert!(repo.delete(tenant, created.id).await.unwrap().is_none());
        }
    }
}

async fn create_instance(
    repo: &dyn PluginInstanceRepository,
    tenant: TenantId,
    parent: Option<PluginInstanceId>,
) -> PluginInstanceId {
    repo.create(
        tenant,
        NewPluginInstance {
            plugin: PluginIdentity {
                name: "example/plugin".parse().unwrap(),
                version: "v1".parse().unwrap(),
            },
            parent,
            config: serde_json::json!({}),
        },
    )
    .await
    .unwrap()
    .id
}

#[tokio::test]
async fn delete_cascades_to_descendants() {
    let (repo, db, tenant, other_tenant, _container) = fixture().await;

    // Check both repository deletes and direct SQL deletes enforce the rule.
    for direct_delete in [false, true] {
        let ancestor = create_instance(&repo, tenant, None).await;
        let parent = create_instance(&repo, tenant, Some(ancestor)).await;
        let sibling = create_instance(&repo, tenant, Some(ancestor)).await;
        let child = create_instance(&repo, tenant, Some(parent)).await;
        let second_child = create_instance(&repo, tenant, Some(parent)).await;
        let grandchild = create_instance(&repo, tenant, Some(child)).await;
        let unrelated = create_instance(&repo, tenant, None).await;
        let other_tenant_child = create_instance(&repo, other_tenant, Some(parent)).await;

        if direct_delete {
            db.query("DELETE $id")
                .bind(("id", parent))
                .await
                .unwrap()
                .check()
                .unwrap();
        } else {
            let deleted = repo.delete(tenant, parent).await.unwrap().unwrap();
            assert_eq!(deleted.id, parent);
        }

        for id in [parent, child, second_child, grandchild] {
            assert!(repo.get(tenant, id).await.unwrap().is_none());
        }

        for id in [ancestor, sibling, unrelated] {
            assert!(repo.get(tenant, id).await.unwrap().is_some());
        }

        assert!(
            repo.get(other_tenant, other_tenant_child)
                .await
                .unwrap()
                .is_some()
        );
        assert!(repo.delete(tenant, parent).await.unwrap().is_none());
    }
}

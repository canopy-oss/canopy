use std::{sync::Arc, time::Duration};

use canopy_plugin_cache::{MockPluginCache, PluginFilePath, PluginIdentity};
use canopy_rpc::RpcRequest;
use canopy_server_repositories::{
    plugin_instance::{NewPluginInstance, PluginInstanceId, PluginInstanceRepository},
    surreal_db::{
        Config, SurrealClientPool, object_store::SurrealObjectRepository,
        plugin_instance::SurrealPluginInstanceRepository,
    },
    tenant::TenantId,
};
use canopy_services::rpc::{PluginService, PluginServiceError};
use serde_json::{Value, json};
use uuid::Uuid;

async fn invoke(service: &PluginService, tenant: TenantId, function: &str, data: Value) -> Value {
    invoke_for_instance(service, tenant, instance(), function, data).await
}

async fn invoke_for_instance(
    service: &PluginService,
    tenant: TenantId,
    instance_id: PluginInstanceId,
    function: &str,
    data: Value,
) -> Value {
    let request_id = Uuid::new_v4();

    let response = service
        .execute_rpc(
            tenant,
            Uuid::from_u128(1).into(),
            instance_id,
            RpcRequest {
                request_id,
                function: function.into(),
                data,
            },
        )
        .await
        .unwrap();

    assert_eq!(response.request_id, request_id);
    assert_eq!(response.code, Some(200), "{}", response.data);

    response.data
}

fn instance() -> PluginInstanceId {
    Uuid::from_u128(0x100).into()
}

/// Run after building canopy/todo, against a disposable SurrealDB 3.2 server.
#[tokio::test]
#[ignore = "requires CANOPY_TODO_COMPONENT and CANOPY_TEST_SURREAL_URL; see plugins/todo/README.md"]
async fn todo_component_exercises_real_tenant_storage() {
    let pool = SurrealClientPool::connect(
        &std::env::var("CANOPY_TEST_SURREAL_URL").unwrap(),
        Config {
            max_capacity: 10,
            idle_time: Duration::from_secs(60),
        },
    )
    .await
    .unwrap();

    let tenant: TenantId = Uuid::new_v4().into();
    let other_tenant: TenantId = Uuid::new_v4().into();

    for tenant in [tenant, other_tenant] {
        pool.client(&tenant.to_string(), "app")
            .await
            .unwrap()
            .query(include_str!(
                "../../canopy-server-repositories/src/surreal_db/init.surql"
            ))
            .await
            .unwrap()
            .check()
            .unwrap();

        pool.client(&tenant.to_string(), "app")
            .await
            .unwrap()
            .query(include_str!("../../dev/todo.surql"))
            .await
            .unwrap()
            .check()
            .unwrap();
    }

    let bytes = std::fs::read(std::env::var("CANOPY_TODO_COMPONENT").unwrap()).unwrap();
    let mut cache = MockPluginCache::new();

    cache.expect_open().returning(move |identity, path| {
        assert_eq!(identity.name.as_str(), "canopy/todo");
        assert_eq!(identity.version.as_str(), "1.0.0");
        assert_eq!(path, &PluginFilePath::server_module());

        Ok(Some(Box::new(std::io::Cursor::new(bytes.clone()))))
    });

    let instances = Arc::new(SurrealPluginInstanceRepository::new(pool.clone()));

    let child = instances
        .create(
            tenant,
            NewPluginInstance {
                plugin: PluginIdentity {
                    name: "canopy/todo".parse().unwrap(),
                    version: "1.0.0".parse().unwrap(),
                },
                parent: Some(instance()),
                config: json!({}),
            },
        )
        .await
        .unwrap();

    let service = PluginService::new(
        instances,
        Arc::new(cache),
        Arc::new(SurrealObjectRepository::new(pool)),
    )
    .unwrap();

    let created = invoke(
        &service,
        tenant,
        "create",
        json!({"id": "a", "title": "  Write storage tests  "}),
    )
    .await;

    assert_eq!(created["title"], "Write storage tests");
    assert_eq!(created["completed"], false);
    assert_eq!(created["revision"], 1);

    let loaded = invoke(&service, tenant, "get", json!({"id": "a"})).await;

    assert_eq!(loaded, created);

    let updated = invoke(
        &service,
        tenant,
        "complete",
        json!({"id": "a", "completed": true}),
    )
    .await;

    assert_eq!(updated["completed"], true);
    assert_eq!(updated["revision"], 2);
    assert_eq!(updated["created_at"], created["created_at"]);

    invoke(
        &service,
        tenant,
        "create",
        json!({"id": "b", "title": "Test ordering"}),
    )
    .await;
    invoke(
        &service,
        tenant,
        "create",
        json!({"id": "c", "title": "Test deletion"}),
    )
    .await;

    let descending = invoke(
        &service,
        tenant,
        "list",
        json!({"limit": 2, "descending": true}),
    )
    .await;

    assert_eq!(descending.as_array().unwrap().len(), 2);
    assert_eq!(descending[0]["id"], "c");
    assert_eq!(descending[1]["id"], "b");

    let isolated = invoke(
        &service,
        other_tenant,
        "list",
        json!({"limit": 100, "descending": false}),
    )
    .await;

    assert_eq!(isolated, json!([]));

    let same_tenant_child = invoke_for_instance(
        &service,
        tenant,
        child.id,
        "list",
        json!({"limit": 100, "descending": false}),
    )
    .await;

    assert_eq!(same_tenant_child, json!([]));

    let child_todo = invoke_for_instance(
        &service,
        tenant,
        child.id,
        "create",
        json!({"id": "a", "title": "Child instance task"}),
    )
    .await;

    assert_eq!(child_todo["revision"], 1);

    let deleted_child =
        invoke_for_instance(&service, tenant, child.id, "delete", json!({"id": "a"})).await;

    assert_eq!(deleted_child, child_todo);

    let root_todo = invoke(&service, tenant, "get", json!({"id": "a"})).await;

    assert_eq!(root_todo, updated);

    let deleted = invoke(&service, tenant, "delete", json!({"id": "b"})).await;

    assert_eq!(deleted["id"], "b");
    assert_eq!(
        invoke(&service, tenant, "get", json!({"id": "b"})).await,
        Value::Null
    );
    assert_eq!(
        invoke(&service, tenant, "delete", json!({"id": "b"})).await,
        Value::Null
    );

    let ascending = invoke(
        &service,
        tenant,
        "list",
        json!({"limit": 100, "descending": false}),
    )
    .await;

    assert_eq!(ascending.as_array().unwrap().len(), 2);
    assert_eq!(ascending[0]["id"], "a");
    assert_eq!(ascending[1]["id"], "c");

    let invalid = service
        .execute_rpc(
            tenant,
            Uuid::from_u128(1).into(),
            instance(),
            RpcRequest {
                request_id: Uuid::new_v4(),
                function: "create".into(),
                data: json!({"id": "d", "title": "  "}),
            },
        )
        .await
        .unwrap();

    assert_eq!(invalid.code, Some(400));

    let missing = service
        .execute_rpc(
            other_tenant,
            Uuid::from_u128(1).into(),
            Uuid::new_v4().into(),
            RpcRequest {
                request_id: Uuid::new_v4(),
                function: "list".into(),
                data: json!({"limit": 100, "descending": false}),
            },
        )
        .await;

    assert!(
        matches!(missing, Err(PluginServiceError::PluginInstanceNotFound)),
        "{missing:?}"
    );
}

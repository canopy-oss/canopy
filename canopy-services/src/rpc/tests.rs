use std::{path::PathBuf, process::Command, sync::OnceLock};

use async_trait::async_trait;
use canopy_plugin_cache::{MockPluginCache, PluginIdentity};
use canopy_server_event_bus::MockEventBus;
use canopy_server_repositories::plugin::{
    CompositeKey, MockPluginRepository, MockPluginRepositoryTransaction, NewPluginInstance, Object,
    PluginInstance, PluginRepositoryError, PluginRepositoryTransaction, Put, Query,
};
use chrono::Utc;
use mockall::{Sequence, predicate::eq};
use uuid::Uuid;

use super::*;

struct ConcurrentTransaction {
    tenant_id: TenantId,
    barrier: tokio::sync::Barrier,
}

#[async_trait]
impl PluginRepositoryTransaction for ConcurrentTransaction {
    async fn create_instance(
        &self,
        _: NewPluginInstance,
    ) -> Result<PluginInstance, PluginRepositoryError> {
        unreachable!()
    }

    async fn get_instance(
        &self,
        _: PluginInstanceId,
    ) -> Result<Option<PluginInstance>, PluginRepositoryError> {
        unreachable!()
    }

    async fn delete_instance(
        &self,
        _: PluginInstanceId,
    ) -> Result<Option<PluginInstance>, PluginRepositoryError> {
        unreachable!()
    }

    async fn put_object(
        &self,
        _: PluginInstanceId,
        _: Put,
    ) -> Result<Object, PluginRepositoryError> {
        unreachable!()
    }

    async fn get_object(
        &self,
        instance_id: PluginInstanceId,
        key: CompositeKey,
    ) -> Result<Option<Object>, PluginRepositoryError> {
        assert!([Uuid::from_u128(1).into(), Uuid::from_u128(4).into()].contains(&self.tenant_id));
        assert_eq!(instance_id, PluginInstanceId::from(Uuid::from_u128(2)));

        assert!(matches!(
            key.collection_key.to_string().as_str(),
            "first" | "second"
        ));

        assert!(key.range_key.is_none());

        self.barrier.wait().await;

        Ok(Some(Object {
            key,
            revision: 1,
            created_at: Utc::now(),
            updated_at: None,
            value: serde_json::json!({ "found": true, "tenant": self.tenant_id.to_string() }),
        }))
    }

    async fn query_objects(
        &self,
        _: PluginInstanceId,
        _: Query,
    ) -> Result<Vec<Object>, PluginRepositoryError> {
        unreachable!()
    }

    async fn delete_object(
        &self,
        _: PluginInstanceId,
        _: CompositeKey,
    ) -> Result<Option<Object>, PluginRepositoryError> {
        unreachable!()
    }

    async fn commit(self: Box<Self>) -> Result<(), PluginRepositoryError> {
        Ok(())
    }

    async fn cancel(self: Box<Self>) -> Result<(), PluginRepositoryError> {
        Ok(())
    }
}

fn fixture() -> &'static Vec<u8> {
    static COMPONENT: OnceLock<Vec<u8>> = OnceLock::new();

    COMPONENT.get_or_init(|| {
        let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/async-plugin/Cargo.toml");

        let target = std::env::temp_dir().join("canopy-async-plugin-fixture");

        let result = Command::new(env!("CARGO"))
            .args([
                "build",
                "--offline",
                "--target",
                "wasm32-unknown-unknown",
                "--manifest-path",
            ])
            .arg(manifest)
            .arg("--target-dir")
            .arg(&target)
            .output()
            .unwrap();

        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );

        let component = target.join("async-plugin.wasm");

        let result = Command::new("wasm-tools")
            .args(["component", "new"])
            .arg(target.join("wasm32-unknown-unknown/debug/async_plugin_fixture.wasm"))
            .arg("-o")
            .arg(&component)
            .output()
            .unwrap();

        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );

        std::fs::read(component).unwrap()
    })
}

fn sample_instance(id: PluginInstanceId) -> PluginInstance {
    PluginInstance {
        id,
        identity: PluginIdentity {
            name: "example/plugin".parse().unwrap(),
            version: "1.0".parse().unwrap(),
        },
        parent: None,
        config: serde_json::Value::Null,
        created_at: Utc::now(),
        updated_at: Utc::now(),
    }
}

fn mock_cache() -> MockPluginCache {
    let mut data = MockPluginCache::new();

    data.expect_open().returning(|_, path| {
        assert_eq!(path, &PluginFilePath::server_module());

        Ok(Some(Box::new(std::io::Cursor::new(fixture().clone()))))
    });

    data
}

fn service() -> PluginService {
    service_with_events(Arc::new(MockEventBus::new()))
}

fn service_with_events(events: Arc<dyn EventBus>) -> PluginService {
    let mut plugins = MockPluginRepository::new();

    plugins.expect_get_instance().returning(|tenant, id| {
        assert!([Uuid::from_u128(1).into(), Uuid::from_u128(4).into()].contains(&tenant));

        Ok(Some(sample_instance(id)))
    });

    plugins.expect_begin_transaction().returning(|tenant_id| {
        Ok(Box::new(ConcurrentTransaction {
            tenant_id,
            barrier: tokio::sync::Barrier::new(2),
        }) as Box<dyn PluginRepositoryTransaction>)
    });

    PluginService::new(Arc::new(plugins), Arc::new(mock_cache()), events).unwrap()
}

fn service_with_transaction(
    transaction: MockPluginRepositoryTransaction,
    events: Arc<dyn EventBus>,
) -> PluginService {
    let mut plugins = MockPluginRepository::new();

    plugins
        .expect_get_instance()
        .once()
        .returning(|_, id| Ok(Some(sample_instance(id))));

    plugins
        .expect_begin_transaction()
        .once()
        .return_once(move |_| Ok(Box::new(transaction) as Box<dyn PluginRepositoryTransaction>));

    PluginService::new(Arc::new(plugins), Arc::new(mock_cache()), events).unwrap()
}

#[tokio::test]
async fn guest_can_await_concurrent_tenant_scoped_storage_calls() {
    let service = service();
    let request_id = Uuid::from_u128(3);

    let response = service
        .execute_rpc(
            Uuid::from_u128(1).into(),
            Uuid::from_u128(5).into(),
            Uuid::from_u128(2).into(),
            RpcRequest {
                request_id,
                function: "concurrent".into(),
                data: serde_json::Value::Null,
            },
        )
        .await
        .unwrap();

    assert_eq!(response, serde_json::json!(true));
}

#[tokio::test]
async fn rpc_preserves_json_and_maps_guest_errors() {
    let service = service();
    let payload = serde_json::json!({ "message": "hello" });

    let ok = service
        .execute_rpc(
            Uuid::from_u128(1).into(),
            Uuid::from_u128(5).into(),
            Uuid::from_u128(2).into(),
            RpcRequest {
                request_id: Uuid::new_v4(),
                function: "echo".into(),
                data: payload.clone(),
            },
        )
        .await
        .unwrap();

    assert_eq!(ok, payload);

    let app_error = service
        .execute_rpc(
            Uuid::from_u128(1).into(),
            Uuid::from_u128(5).into(),
            Uuid::from_u128(2).into(),
            RpcRequest {
                request_id: Uuid::new_v4(),
                function: "app-error".into(),
                data: serde_json::Value::Null,
            },
        )
        .await;

    assert!(matches!(
        app_error,
        Err(PluginServiceError::PluginError(status))
            if status.code == RpcCode::InvalidArgument
                && status.message == "invalid state"
                && status.details == Some(serde_json::json!({ "reason": "invalid_state" }))
    ));

    let missing = service
        .execute_rpc(
            Uuid::from_u128(1).into(),
            Uuid::from_u128(5).into(),
            Uuid::from_u128(2).into(),
            RpcRequest {
                request_id: Uuid::new_v4(),
                function: "missing".into(),
                data: serde_json::Value::Null,
            },
        )
        .await;

    assert!(matches!(
        missing,
        Err(PluginServiceError::PluginError(status)) if status.code == RpcCode::Unimplemented
    ));

    let runtime_error = service
        .execute_rpc(
            Uuid::from_u128(1).into(),
            Uuid::from_u128(5).into(),
            Uuid::from_u128(2).into(),
            RpcRequest {
                request_id: Uuid::new_v4(),
                function: "runtime-error".into(),
                data: serde_json::Value::Null,
            },
        )
        .await;

    assert!(matches!(
        runtime_error,
        Err(PluginServiceError::PluginRuntimeError(_))
    ));
}

#[test]
fn linker_exposes_only_selected_wasi_interfaces() {
    let service = service();

    for (interface, function, result) in [
        (
            "wasi:clocks/wall-clock@0.2.0",
            "resolution",
            "(record (field \"seconds\" u64) (field \"nanoseconds\" u32))",
        ),
        ("wasi:clocks/monotonic-clock@0.2.0", "now", "u64"),
        ("wasi:random/random@0.2.0", "get-random-u64", "u64"),
        (
            "wasi:random/insecure@0.2.0",
            "get-insecure-random-u64",
            "u64",
        ),
        (
            "wasi:random/insecure-seed@0.2.0",
            "insecure-seed",
            "(tuple u64 u64)",
        ),
    ] {
        let (types, result) = if interface.starts_with("wasi:clocks/wall-clock") {
            (
                format!("(type $raw {result}) (export \"datetime\" (type $datetime (eq $raw)))"),
                "$datetime",
            )
        } else {
            (String::new(), result)
        };

        let wat = format!(
            "(component (import \"{interface}\" (instance {types} (export \"{function}\" (func (result {result}))))))"
        );

        let component = Component::new(&service.engine, &wat)
            .unwrap_or_else(|error| panic!("{interface}: {error:?}\n{wat}"));

        service.linker.instantiate_pre(&component).unwrap();
    }

    for (interface, exports) in [
        (
            "wasi:filesystem/types@0.2.0",
            "(export \"descriptor\" (type (sub resource)))",
        ),
        (
            "wasi:sockets/network@0.2.0",
            "(export \"network\" (type (sub resource)))",
        ),
        (
            "wasi:cli/environment@0.2.0",
            "(export \"get-environment\" (func (result (list (tuple string string)))))",
        ),
        (
            "wasi:io/streams@0.2.0",
            "(export \"output-stream\" (type (sub resource)))",
        ),
    ] {
        let wat = format!("(component (import \"{interface}\" (instance {exports})))");

        let component = Component::new(&service.engine, &wat)
            .unwrap_or_else(|error| panic!("{interface}: {error:?}\n{wat}"));

        assert!(
            service.linker.instantiate_pre(&component).is_err(),
            "{interface} should be unresolved"
        );
    }
}

#[tokio::test]
async fn shared_engine_and_linker_keep_request_tenants_separate() {
    let service = service();

    for tenant in [1, 4] {
        let tenant_id = Uuid::from_u128(tenant);

        let response = service
            .execute_rpc(
                tenant_id.into(),
                Uuid::from_u128(5).into(),
                Uuid::from_u128(2).into(),
                RpcRequest {
                    request_id: Uuid::new_v4(),
                    function: "tenant".into(),
                    data: serde_json::Value::Null,
                },
            )
            .await
            .unwrap();

        assert_eq!(response["tenant"], tenant_id.to_string());
    }
}

#[tokio::test]
async fn plugin_events_are_published_only_after_transaction_commits() {
    let tenant_id: TenantId = Uuid::from_u128(1).into();
    let instance_id: PluginInstanceId = Uuid::from_u128(2).into();
    let mut seq = Sequence::new();
    let mut tx = MockPluginRepositoryTransaction::new();
    let mut events_bus = MockEventBus::new();

    tx.expect_commit()
        .once()
        .in_sequence(&mut seq)
        .returning(|| Ok(()));

    tx.expect_cancel().never();

    events_bus
        .expect_publish()
        .once()
        .in_sequence(&mut seq)
        .with(
            eq(tenant_id),
            eq(Event {
                name: "todo.created".into(),
                source: EventSource::PluginInstance { instance_id },
                payload: serde_json::json!({ "id": "a", "title": "Write storage tests" }),
            }),
        )
        .returning(|_, _| Ok(()));

    let service = service_with_transaction(tx, Arc::new(events_bus));

    let response = service
        .execute_rpc(
            tenant_id,
            Uuid::from_u128(5).into(),
            instance_id,
            RpcRequest {
                request_id: Uuid::new_v4(),
                function: "emit".into(),
                data: serde_json::json!(null),
            },
        )
        .await
        .unwrap();

    assert_eq!(response, serde_json::Value::Null);
}

#[tokio::test]
async fn commit_failure_prevents_event_publication() {
    let tenant_id: TenantId = Uuid::from_u128(1).into();
    let instance_id: PluginInstanceId = Uuid::from_u128(2).into();
    let mut tx = MockPluginRepositoryTransaction::new();
    let mut events_bus = MockEventBus::new();

    tx.expect_commit()
        .once()
        .returning(|| Err(PluginRepositoryError::TransactionConflict));

    tx.expect_cancel().never();
    events_bus.expect_publish().never();

    let service = service_with_transaction(tx, Arc::new(events_bus));

    let result = service
        .execute_rpc(
            tenant_id,
            Uuid::from_u128(5).into(),
            instance_id,
            RpcRequest {
                request_id: Uuid::new_v4(),
                function: "emit".into(),
                data: serde_json::json!(null),
            },
        )
        .await;

    assert!(matches!(
        result,
        Err(PluginServiceError::InternalEngineError(_))
    ));
}

#[tokio::test]
async fn invalid_event_payloads_cancel_transaction_without_publishing() {
    let tenant_id: TenantId = Uuid::from_u128(1).into();
    let instance_id: PluginInstanceId = Uuid::from_u128(2).into();

    for function in [
        "emit-invalid",
        "emit-empty-name",
        "app-error",
        "runtime-error",
    ] {
        let mut tx = MockPluginRepositoryTransaction::new();
        let mut events_bus = MockEventBus::new();

        tx.expect_commit().never();
        tx.expect_cancel().once().returning(|| Ok(()));
        events_bus.expect_publish().never();

        let service = service_with_transaction(tx, Arc::new(events_bus));

        let result = service
            .execute_rpc(
                tenant_id,
                Uuid::from_u128(5).into(),
                instance_id,
                RpcRequest {
                    request_id: Uuid::new_v4(),
                    function: function.into(),
                    data: serde_json::json!(null),
                },
            )
            .await;

        assert!(result.is_err(), "{function} should fail");
    }
}

#[tokio::test]
async fn guest_can_manage_child_plugin_instances_and_storage_in_one_transaction() {
    let tenant_id: TenantId = Uuid::from_u128(1).into();
    let parent_id: PluginInstanceId = Uuid::from_u128(2).into();
    let child_id: PluginInstanceId = Uuid::from_u128(99).into();
    let mut seq = Sequence::new();
    let mut tx = MockPluginRepositoryTransaction::new();

    let child = PluginInstance {
        id: child_id,
        identity: PluginIdentity {
            name: "example/child".parse().unwrap(),
            version: "1.0.0".parse().unwrap(),
        },
        parent: Some(parent_id),
        config: serde_json::json!({ "enabled": true }),
        created_at: Utc::now(),
        updated_at: Utc::now(),
    };

    let created_child = child.clone();

    tx.expect_create_instance()
        .once()
        .in_sequence(&mut seq)
        .returning(move |new_instance| {
            assert_eq!(new_instance.plugin.name.as_str(), "example/child");
            assert_eq!(new_instance.plugin.version.as_str(), "1.0.0");
            assert_eq!(new_instance.parent, Some(parent_id));
            assert_eq!(new_instance.config, serde_json::json!({ "enabled": true }));

            Ok(created_child.clone())
        });

    let fetched_child = child.clone();

    tx.expect_get_instance()
        .once()
        .in_sequence(&mut seq)
        .with(eq(child_id))
        .returning(move |_| Ok(Some(fetched_child.clone())));

    tx.expect_put_object()
        .once()
        .in_sequence(&mut seq)
        .returning(move |instance_id, put| {
            assert_eq!(instance_id, parent_id);
            assert_eq!(put.key.collection_key.to_string(), "children");

            assert_eq!(
                put.key.range_key.as_ref().map(ToString::to_string),
                Some(child_id.to_string())
            );

            Ok(Object {
                key: put.key,
                revision: 1,
                created_at: Utc::now(),
                updated_at: None,
                value: put.value,
            })
        });

    let deleted_child = child.clone();

    tx.expect_delete_instance()
        .once()
        .in_sequence(&mut seq)
        .with(eq(child_id))
        .returning(move |_| Ok(Some(deleted_child.clone())));

    tx.expect_commit()
        .once()
        .in_sequence(&mut seq)
        .returning(|| Ok(()));

    tx.expect_cancel().never();

    let service = service_with_transaction(tx, Arc::new(MockEventBus::new()));

    let response = service
        .execute_rpc(
            tenant_id,
            Uuid::from_u128(5).into(),
            parent_id,
            RpcRequest {
                request_id: Uuid::new_v4(),
                function: "manage-child".into(),
                data: serde_json::Value::Null,
            },
        )
        .await
        .unwrap();

    assert_eq!(
        response,
        serde_json::json!({ "child_id": child_id.to_string() })
    );
}

#[tokio::test]
async fn plugin_receives_instance_config_in_request_context() {
    let tenant_id: TenantId = Uuid::from_u128(1).into();
    let instance_id: PluginInstanceId = Uuid::from_u128(2).into();
    let expected_config = serde_json::json!({
        "plugins": [
            { "name": "canopy/todo", "version": "1.0.0" }
        ]
    });

    let mut plugins = MockPluginRepository::new();
    let config = expected_config.clone();

    plugins
        .expect_get_instance()
        .once()
        .returning(move |_, id| {
            let mut instance = sample_instance(id);
            instance.config = config.clone();

            Ok(Some(instance))
        });

    plugins.expect_begin_transaction().once().returning(|_| {
        let mut tx = MockPluginRepositoryTransaction::new();
        tx.expect_commit().once().returning(|| Ok(()));
        tx.expect_cancel().never();

        Ok(Box::new(tx) as Box<dyn PluginRepositoryTransaction>)
    });

    let service = PluginService::new(
        Arc::new(plugins),
        Arc::new(mock_cache()),
        Arc::new(MockEventBus::new()),
    )
    .unwrap();

    let response = service
        .execute_rpc(
            tenant_id,
            Uuid::from_u128(5).into(),
            instance_id,
            RpcRequest {
                request_id: Uuid::new_v4(),
                function: "config".into(),
                data: serde_json::Value::Null,
            },
        )
        .await
        .unwrap();

    assert_eq!(response, expected_config);
}

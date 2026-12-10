use std::{path::PathBuf, process::Command, sync::OnceLock};

use async_trait::async_trait;
use canopy_plugin_cache::{MockPluginCache, PluginIdentity};
use canopy_server_event_bus::MockEventBus;
use canopy_server_repositories::{
    object_store::{CompositeKey, Object, ObjectRepositoryError, Put, Query},
    plugin_instance::{MockPluginInstanceRepository, PluginInstance},
};
use chrono::Utc;
use mockall::predicate::eq;
use uuid::Uuid;

use super::*;

struct ConcurrentObjects {
    barrier: tokio::sync::Barrier,
}

#[async_trait]
impl ObjectRepository for ConcurrentObjects {
    async fn put(&self, _: &str, _: Put) -> Result<Object, ObjectRepositoryError> {
        unreachable!()
    }

    async fn get(
        &self,
        tenant_id: &str,
        key: CompositeKey,
    ) -> Result<Option<Object>, ObjectRepositoryError> {
        assert!(
            [
                Uuid::from_u128(1).to_string(),
                Uuid::from_u128(4).to_string()
            ]
            .contains(&tenant_id.to_owned())
        );

        assert!(matches!(
            key.collection_key.to_string().as_str(),
            "00000000-0000-0000-0000-000000000002:first"
                | "00000000-0000-0000-0000-000000000002:second"
        ));

        assert!(key.range_key.is_none());

        // Neither call can complete until the guest starts both reads.
        self.barrier.wait().await;

        Ok(Some(Object {
            key,
            revision: 1,
            created_at: Utc::now(),
            updated_at: None,
            value: serde_json::json!({ "found": true, "tenant": tenant_id }),
        }))
    }

    async fn query(&self, _: &str, _: Query) -> Result<Vec<Object>, ObjectRepositoryError> {
        unreachable!()
    }

    async fn delete(
        &self,
        _: &str,
        _: CompositeKey,
    ) -> Result<Option<Object>, ObjectRepositoryError> {
        unreachable!()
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

fn service() -> PluginService {
    service_with_events(Arc::new(MockEventBus::new()))
}

fn service_with_events(events: Arc<dyn EventBus>) -> PluginService {
    let mut instances = MockPluginInstanceRepository::new();

    instances.expect_get().returning(|tenant, id| {
        assert!([Uuid::from_u128(1).into(), Uuid::from_u128(4).into()].contains(&tenant));

        Ok(Some(PluginInstance {
            id,
            identity: PluginIdentity {
                name: "example/plugin".parse().unwrap(),
                version: "1.0".parse().unwrap(),
            },
            parent: None,
            config: serde_json::Value::Null,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        }))
    });

    let mut data = MockPluginCache::new();

    data.expect_open().returning(|_, path| {
        assert_eq!(path, &PluginFilePath::server_module());

        Ok(Some(Box::new(std::io::Cursor::new(fixture().clone()))))
    });

    PluginService::new(
        Arc::new(instances),
        Arc::new(data),
        Arc::new(ConcurrentObjects {
            barrier: tokio::sync::Barrier::new(2),
        }),
        events,
    )
    .unwrap()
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
async fn plugin_events_are_published_after_successful_invocations() {
    let tenant_id: TenantId = Uuid::from_u128(1).into();
    let instance_id: PluginInstanceId = Uuid::from_u128(2).into();
    let mut events_bus = MockEventBus::new();

    events_bus
        .expect_publish()
        .once()
        .with(
            eq(tenant_id),
            eq(Event {
                name: "todo.created".into(),
                source: EventSource::PluginInstance { instance_id },
                payload: serde_json::json!({ "id": "a", "title": "Write storage tests" }),
            }),
        )
        .returning(|_, _| Ok(()));

    let service = service_with_events(Arc::new(events_bus));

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
async fn invalid_event_payloads_reject_the_response_without_publishing() {
    let tenant_id = Uuid::from_u128(1).into();
    let instance_id = Uuid::from_u128(2).into();
    let mut events_bus = MockEventBus::new();

    events_bus.expect_publish().never();

    let service = service_with_events(Arc::new(events_bus));

    let result = service
        .execute_rpc(
            tenant_id,
            Uuid::from_u128(5).into(),
            instance_id,
            RpcRequest {
                request_id: Uuid::new_v4(),
                function: "emit-invalid".into(),
                data: serde_json::json!(null),
            },
        )
        .await;

    assert!(result.is_err());
}

#[tokio::test]
async fn empty_event_names_reject_the_response_without_publishing() {
    let tenant_id = Uuid::from_u128(1).into();
    let instance_id = Uuid::from_u128(2).into();
    let mut events_bus = MockEventBus::new();

    events_bus.expect_publish().never();

    let service = service_with_events(Arc::new(events_bus));

    let result = service
        .execute_rpc(
            tenant_id,
            Uuid::from_u128(5).into(),
            instance_id,
            RpcRequest {
                request_id: Uuid::new_v4(),
                function: "emit-empty-name".into(),
                data: serde_json::json!(null),
            },
        )
        .await;

    assert!(result.is_err());
}

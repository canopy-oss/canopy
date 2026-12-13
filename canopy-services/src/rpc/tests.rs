use std::{path::PathBuf, process::Command, sync::OnceLock};

use async_trait::async_trait;
use canopy_plugin_cache::{MockPluginCache, PluginIdentity};
use canopy_server_event_bus::MockEventBus;
use canopy_server_repositories::{
    plugin::{
        AccessMode, AccessScope, CompositeKey, InstanceAccess, JsonObject, MockPluginRepository,
        MockPluginRepositoryTransaction, NewPluginInstance, Object, ObjectPage, PluginInstance,
        PluginPolicy, PluginRepositoryError, PluginRepositoryTransaction, Put, Query,
    },
    tenant::MockTenantRepository,
    users::MockUserRepository,
};
use chrono::Utc;
use mockall::{Sequence, predicate::eq};
use uuid::Uuid;

use super::*;

struct TestTransaction {
    tenant_id: TenantId,
    actor_id: UserId,
}

#[async_trait]
impl PluginRepositoryTransaction for TestTransaction {
    async fn access(
        &mut self,
        id: PluginInstanceId,
        _: AccessScope,
    ) -> Result<Vec<InstanceAccess>, PluginRepositoryError> {
        Ok(public_access(id))
    }

    async fn effective_policy(
        &mut self,
        _: PluginInstanceId,
    ) -> Result<PluginPolicy, PluginRepositoryError> {
        Ok(PluginPolicy::Public)
    }

    async fn list_children(
        &mut self,
        _: PluginInstanceId,
        _: canopy_protocol::ChildQuery,
    ) -> Result<canopy_protocol::ChildPage, PluginRepositoryError> {
        unreachable!()
    }

    async fn update_access_policy(
        &mut self,
        _: PluginInstanceId,
        _: PluginPolicy,
    ) -> Result<PluginInstance, PluginRepositoryError> {
        unreachable!()
    }

    async fn create_instance(
        &mut self,
        _: NewPluginInstance,
    ) -> Result<PluginInstance, PluginRepositoryError> {
        unreachable!()
    }

    async fn get_instance(
        &mut self,
        _: PluginInstanceId,
    ) -> Result<Option<PluginInstance>, PluginRepositoryError> {
        unreachable!()
    }

    async fn delete_instance(
        &mut self,
        _: PluginInstanceId,
    ) -> Result<Option<PluginInstance>, PluginRepositoryError> {
        unreachable!()
    }

    async fn update_config(
        &mut self,
        _: PluginInstanceId,
        _: JsonObject,
    ) -> Result<PluginInstance, PluginRepositoryError> {
        unreachable!()
    }

    async fn update_metadata(
        &mut self,
        _: PluginInstanceId,
        _: JsonObject,
    ) -> Result<PluginInstance, PluginRepositoryError> {
        unreachable!()
    }

    async fn put_object(
        &mut self,
        _: PluginInstanceId,
        _: Put,
    ) -> Result<Object, PluginRepositoryError> {
        unreachable!()
    }

    async fn get_object(
        &mut self,
        instance_id: PluginInstanceId,
        key: CompositeKey,
    ) -> Result<Option<Object>, PluginRepositoryError> {
        assert!([Uuid::from_u128(1).into(), Uuid::from_u128(4).into()].contains(&self.tenant_id));
        assert_eq!(instance_id, PluginInstanceId::from(Uuid::from_u128(2)));
        assert_eq!(self.actor_id, UserId::from(Uuid::from_u128(5)));

        assert!(matches!(
            key.collection_key.to_string().as_str(),
            "first" | "second"
        ));

        assert!(key.range_key.is_none());

        tokio::task::yield_now().await;

        Ok(Some(Object {
            key,
            revision: 1,
            created_at: Utc::now(),
            updated_at: None,
            created_by: Uuid::from_u128(5).into(),
            updated_by: Uuid::from_u128(5).into(),
            value: serde_json::json!({ "found": true, "tenant": self.tenant_id.to_string() }),
        }))
    }

    async fn query_objects(
        &mut self,
        _: PluginInstanceId,
        _: Query,
    ) -> Result<ObjectPage, PluginRepositoryError> {
        unreachable!()
    }

    async fn delete_object(
        &mut self,
        _: PluginInstanceId,
        _: CompositeKey,
    ) -> Result<Option<Object>, PluginRepositoryError> {
        unreachable!()
    }

    async fn commit(self: Box<Self>) -> Result<(), PluginRepositoryError> {
        Ok(())
    }

    async fn rollback(self: Box<Self>) -> Result<(), PluginRepositoryError> {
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
        config: JsonObject::new(),
        metadata: JsonObject::new(),
        created_at: Utc::now(),
        updated_at: Utc::now(),
        created_by: Uuid::from_u128(5).into(),
        updated_by: Uuid::from_u128(5).into(),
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

fn public_access(id: PluginInstanceId) -> Vec<InstanceAccess> {
    vec![InstanceAccess {
        id,
        mode: AccessMode::Public,
        member: false,
    }]
}

fn authorization(plugins: Arc<dyn PluginRepository>) -> Arc<AuthorizationService> {
    Arc::new(AuthorizationService::new(
        Arc::new(MockUserRepository::new()),
        Arc::new(MockTenantRepository::new()),
        plugins,
    ))
}

fn service() -> PluginService {
    service_with_events(Arc::new(MockEventBus::new()))
}

fn service_with_events(events: Arc<dyn EventBus>) -> PluginService {
    let mut plugins = MockPluginRepository::new();

    plugins
        .expect_access_path()
        .returning(|_, _, id| Ok(public_access(id)));

    plugins.expect_get_instance().returning(|tenant, id| {
        assert!([Uuid::from_u128(1).into(), Uuid::from_u128(4).into()].contains(&tenant));

        Ok(Some(sample_instance(id)))
    });

    plugins
        .expect_begin_transaction()
        .returning(|tenant_id, actor_id| {
            Ok(Box::new(TestTransaction {
                tenant_id,
                actor_id,
            }) as Box<dyn PluginRepositoryTransaction>)
        });

    let plugins: Arc<dyn PluginRepository> = Arc::new(plugins);

    PluginService::new(
        plugins.clone(),
        authorization(plugins),
        Arc::new(mock_cache()),
        events,
    )
    .unwrap()
}

fn service_with_transaction(
    transaction: MockPluginRepositoryTransaction,
    events: Arc<dyn EventBus>,
) -> PluginService {
    let mut plugins = MockPluginRepository::new();

    plugins
        .expect_access_path()
        .returning(|_, _, id| Ok(public_access(id)));

    plugins
        .expect_get_instance()
        .once()
        .returning(|_, id| Ok(Some(sample_instance(id))));

    plugins
        .expect_begin_transaction()
        .once()
        .return_once(move |_, _| Ok(Box::new(transaction) as Box<dyn PluginRepositoryTransaction>));

    let plugins: Arc<dyn PluginRepository> = Arc::new(plugins);

    PluginService::new(
        plugins.clone(),
        authorization(plugins),
        Arc::new(mock_cache()),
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
async fn plugin_events_are_published_only_after_transaction_commits() {
    let tenant_id: TenantId = Uuid::from_u128(1).into();
    let instance_id: PluginInstanceId = Uuid::from_u128(2).into();
    let mut seq = Sequence::new();
    let mut tx = MockPluginRepositoryTransaction::new();

    tx.expect_access().returning(|id, _| Ok(public_access(id)));

    let mut events_bus = MockEventBus::new();

    let policy = PluginPolicy::Membership {
        users: vec![Uuid::from_u128(5).into()],
        groups: vec![],
    };

    let expected_policy = policy.clone();

    tx.expect_effective_policy()
        .once()
        .in_sequence(&mut seq)
        .with(eq(instance_id))
        .returning(move |_| Ok(policy.clone()));

    tx.expect_commit()
        .once()
        .in_sequence(&mut seq)
        .returning(|| Ok(()));

    tx.expect_rollback().never();

    events_bus
        .expect_publish()
        .once()
        .in_sequence(&mut seq)
        .with(
            eq(tenant_id),
            eq(EventBusMessage {
                event: Event {
                    name: "todo.created".into(),
                    source: EventSource::PluginInstance { instance_id },
                    payload: serde_json::json!({ "id": "a", "title": "Write storage tests" }),
                },
                access: expected_policy,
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

    tx.expect_access().returning(|id, _| Ok(public_access(id)));

    let mut events_bus = MockEventBus::new();

    tx.expect_effective_policy()
        .once()
        .returning(|_| Ok(PluginPolicy::Public));

    tx.expect_commit()
        .once()
        .returning(|| Err(PluginRepositoryError::TransactionConflict));

    tx.expect_rollback().never();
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

        tx.expect_access().returning(|id, _| Ok(public_access(id)));

        let mut events_bus = MockEventBus::new();

        tx.expect_commit().never();
        tx.expect_rollback().once().returning(|| Ok(()));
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
async fn host_forwards_positive_page_limits_and_preserves_cursors() {
    use canopy_protocol::{ChildCursor, ChildPage, Direction, ObjectCursor};

    let parent = PluginInstanceId::from(Uuid::new_v4());

    let child_cursor = ChildCursor {
        created_at: Utc::now(),
        id: Uuid::new_v4().into(),
    };

    let object_cursor = ObjectCursor {
        range_key: Some("task-3".parse().unwrap()),
    };

    let mut tx = MockPluginRepositoryTransaction::new();
    let mut sequence = Sequence::new();

    tx.expect_access().returning(|id, _| Ok(public_access(id)));

    for limit in [u16::MAX, 7] {
        tx.expect_list_children()
            .once()
            .in_sequence(&mut sequence)
            .returning(move |id, query| {
                assert_eq!(id, parent);
                assert_eq!(query.limit.get(), limit);
                assert_eq!(query.after, (limit == 7).then_some(child_cursor));

                Ok(ChildPage {
                    children: Vec::new(),
                    next: Some(child_cursor),
                })
            });

        let cursor = object_cursor.clone();

        tx.expect_query_objects()
            .once()
            .in_sequence(&mut sequence)
            .returning(move |id, query| {
                assert_eq!(id, parent);
                assert_eq!(query.limit.get(), limit);
                assert_eq!(query.direction, Direction::Desc);
                assert_eq!(query.after.as_ref(), (limit == 7).then_some(&cursor));

                Ok(ObjectPage {
                    objects: Vec::new(),
                    next: Some(cursor.clone()),
                })
            });
    }

    tx.expect_commit().once().returning(|| Ok(()));

    let service = service_with_transaction(tx, Arc::new(MockEventBus::new()));

    let response = service
        .execute_rpc(
            Uuid::new_v4().into(),
            Uuid::new_v4().into(),
            parent,
            RpcRequest {
                request_id: Uuid::new_v4(),
                function: "page-limits".into(),
                data: serde_json::Value::Null,
            },
        )
        .await
        .unwrap();

    assert_eq!(response, true);
}

#[tokio::test]
async fn guest_can_manage_child_plugin_instances_and_storage_in_one_transaction() {
    let tenant_id: TenantId = Uuid::from_u128(1).into();
    let parent_id: PluginInstanceId = Uuid::from_u128(2).into();
    let child_id: PluginInstanceId = Uuid::from_u128(99).into();
    let mut seq = Sequence::new();
    let mut tx = MockPluginRepositoryTransaction::new();

    tx.expect_access().returning(|id, _| Ok(public_access(id)));

    let child = PluginInstance {
        id: child_id,
        identity: PluginIdentity {
            name: "example/child".parse().unwrap(),
            version: "1.0.0".parse().unwrap(),
        },
        parent: Some(parent_id),
        config: serde_json::json!({ "enabled": true })
            .as_object()
            .cloned()
            .unwrap(),
        metadata: JsonObject::new(),
        created_at: Utc::now(),
        updated_at: Utc::now(),
        created_by: Uuid::from_u128(5).into(),
        updated_by: Uuid::from_u128(5).into(),
    };

    let created_child = child.clone();

    tx.expect_create_instance()
        .once()
        .in_sequence(&mut seq)
        .returning(move |new_instance| {
            assert_eq!(new_instance.plugin.name.as_str(), "example/child");
            assert_eq!(new_instance.plugin.version.as_str(), "1.0.0");
            assert_eq!(new_instance.parent, Some(parent_id));

            assert_eq!(
                serde_json::Value::Object(new_instance.metadata),
                serde_json::json!({"title": "Example"})
            );

            assert_eq!(
                serde_json::Value::Object(new_instance.config),
                serde_json::json!({ "enabled": true })
            );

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
                created_by: Uuid::from_u128(5).into(),
                updated_by: Uuid::from_u128(5).into(),
                value: put.value,
            })
        });

    let checked_child = child.clone();

    tx.expect_get_instance()
        .once()
        .in_sequence(&mut seq)
        .with(eq(child_id))
        .returning(move |_| Ok(Some(checked_child.clone())));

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

    tx.expect_rollback().never();

    let mut events = MockEventBus::new();

    events.expect_publish().never();

    let service = service_with_transaction(tx, Arc::new(events));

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

fn parented(id: PluginInstanceId, parent: Option<PluginInstanceId>) -> PluginInstance {
    PluginInstance {
        id,
        identity: PluginIdentity {
            name: "example/child".parse().unwrap(),
            version: "1.0.0".parse().unwrap(),
        },
        parent,
        config: JsonObject::new(),
        metadata: JsonObject::new(),
        created_at: Utc::now(),
        updated_at: Utc::now(),
        created_by: Uuid::from_u128(5).into(),
        updated_by: Uuid::from_u128(5).into(),
    }
}

#[tokio::test]
async fn direct_child_returns_only_instances_parented_to_the_caller() {
    let caller: PluginInstanceId = Uuid::from_u128(2).into();
    let child: PluginInstanceId = Uuid::from_u128(99).into();
    let grandchild: PluginInstanceId = Uuid::from_u128(100).into();
    let parentless: PluginInstanceId = Uuid::from_u128(101).into();
    let stranger: PluginInstanceId = Uuid::from_u128(102).into();

    let child_instance = parented(child, Some(caller));
    let grandchild_instance = parented(grandchild, Some(child));
    let parentless_instance = parented(parentless, None);
    let stranger_instance = parented(stranger, Some(Uuid::from_u128(7).into()));

    let mut tx = MockPluginRepositoryTransaction::new();

    tx.expect_access().returning(|id, _| Ok(public_access(id)));

    tx.expect_get_instance().returning(move |id| {
        if id == child {
            return Ok(Some(child_instance.clone()));
        }

        if id == grandchild {
            return Ok(Some(grandchild_instance.clone()));
        }

        if id == parentless {
            return Ok(Some(parentless_instance.clone()));
        }

        if id == stranger {
            return Ok(Some(stranger_instance.clone()));
        }

        Ok(None)
    });

    let mut transaction: Box<dyn PluginRepositoryTransaction> = Box::new(tx);

    let direct = super::runtime::direct_child(&mut transaction, caller, child)
        .await
        .unwrap();

    assert_eq!(direct.map(|instance| instance.id), Some(child));

    for target in [grandchild, parentless, stranger, caller] {
        assert!(
            super::runtime::direct_child(&mut transaction, caller, target)
                .await
                .unwrap()
                .is_none(),
            "{target:?} is not a direct child of {caller:?}"
        );
    }
}

#[tokio::test]
async fn not_found_is_reported_as_an_invalid_argument() {
    use super::canopy::server_plugin::plugin_runtime_service as bindings;

    let error = super::runtime::not_found();

    assert!(matches!(error, bindings::RuntimeError::InvalidArgument(_)));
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

    plugins
        .expect_access_path()
        .returning(|_, _, id| Ok(public_access(id)));

    let config = expected_config.as_object().cloned().unwrap();

    plugins
        .expect_get_instance()
        .once()
        .returning(move |_, id| {
            let mut instance = sample_instance(id);
            instance.config = config.clone();

            Ok(Some(instance))
        });

    plugins.expect_begin_transaction().once().returning(|_, _| {
        let mut tx = MockPluginRepositoryTransaction::new();

        tx.expect_access().returning(|id, _| Ok(public_access(id)));

        tx.expect_commit().once().returning(|| Ok(()));
        tx.expect_rollback().never();

        Ok(Box::new(tx) as Box<dyn PluginRepositoryTransaction>)
    });

    let plugins: Arc<dyn PluginRepository> = Arc::new(plugins);

    let service = PluginService::new(
        plugins.clone(),
        authorization(plugins),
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

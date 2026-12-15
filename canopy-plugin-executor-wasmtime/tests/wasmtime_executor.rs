use std::{path::PathBuf, process::Command, sync::Arc, sync::OnceLock};

use canopy_plugin_cache::{
    MockPluginCache, PluginFilePath, PluginIdentity, PluginName, PluginVersion,
};
use canopy_plugin_executor_wasmtime::{WasmtimeExecutorConfig, WasmtimePluginExecutor};
use canopy_protocol::{
    JsonObject, PluginInstance, PluginInstanceId, TenantId, UserId, rpc::RpcCode,
};
use canopy_server_repositories::plugin::Object;
use canopy_services::rpc::{
    MockCanopyPluginRuntime, PluginExecutor, PluginExecutorError, PluginInvocation,
};
use chrono::Utc;
use uuid::Uuid;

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
    let now = Utc::now();

    PluginInstance {
        id,
        identity: PluginIdentity::new(
            PluginName::new("example/plugin").unwrap(),
            PluginVersion::new("1.0.0").unwrap(),
        ),
        parent: None,
        config: JsonObject::new(),
        metadata: JsonObject::new(),
        created_at: now,
        updated_at: now,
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

fn executor() -> WasmtimePluginExecutor {
    WasmtimePluginExecutor::new(Arc::new(mock_cache()), WasmtimeExecutorConfig::default()).unwrap()
}

fn invocation(
    tenant_id: TenantId,
    user_id: UserId,
    instance: PluginInstance,
    function: &str,
    args: serde_json::Value,
) -> PluginInvocation {
    PluginInvocation {
        tenant_id,
        user_id,
        instance,
        function: function.into(),
        args: args.to_string(),
    }
}

#[tokio::test]
async fn describe_invokes_wasm_export_and_reports_raw_bytes() {
    let executor = executor();
    let identity = PluginIdentity::new(
        PluginName::new("example/plugin").unwrap(),
        PluginVersion::new("1.0.0").unwrap(),
    );

    let described = executor.describe(&identity).await.unwrap();

    assert_eq!(
        described.value.description.as_deref(),
        Some("Async test fixture plugin")
    );
    assert_eq!(described.value.methods.len(), 5);
    assert_eq!(described.value.methods[0].name, "echo");
    assert!(described.raw_bytes > 0);
}

#[tokio::test]
async fn guest_can_await_concurrent_storage_calls_via_runtime_port() {
    let executor = executor();
    let tenant_id = TenantId::from(Uuid::from_u128(1));
    let user_id = UserId::from(Uuid::from_u128(5));
    let instance = sample_instance(Uuid::from_u128(2).into());

    let mut runtime = MockCanopyPluginRuntime::new();

    runtime.expect_get_object().returning(move |key| {
        assert!(matches!(
            key.collection_key.to_string().as_str(),
            "first" | "second"
        ));
        assert!(key.range_key.is_none());

        Ok(Some(Object {
            key,
            revision: 1,
            created_at: Utc::now(),
            updated_at: None,
            created_by: user_id,
            updated_by: user_id,
            value: serde_json::json!({ "found": true, "tenant": tenant_id.to_string() }),
        }))
    });

    let output = executor
        .invoke(
            invocation(
                tenant_id,
                user_id,
                instance,
                "concurrent",
                serde_json::json!({}),
            ),
            Arc::new(runtime),
        )
        .await
        .unwrap();

    assert_eq!(output.data.value, serde_json::json!(true));
    assert!(output.data.raw_bytes > 0);
}

#[tokio::test]
async fn invoke_preserves_json_and_maps_guest_errors() {
    let executor = executor();
    let tenant_id = TenantId::from(Uuid::from_u128(1));
    let user_id = UserId::from(Uuid::from_u128(5));
    let instance = sample_instance(Uuid::from_u128(2).into());
    let payload = serde_json::json!({ "message": "hello", "count": 2 });

    let output = executor
        .invoke(
            invocation(
                tenant_id,
                user_id,
                instance.clone(),
                "echo",
                payload.clone(),
            ),
            Arc::new(MockCanopyPluginRuntime::new()),
        )
        .await
        .unwrap();

    assert_eq!(output.data.value, payload);

    let outcome = executor
        .invoke(
            invocation(
                tenant_id,
                user_id,
                instance.clone(),
                "app_error",
                serde_json::json!({}),
            ),
            Arc::new(MockCanopyPluginRuntime::new()),
        )
        .await;

    assert!(matches!(
        outcome,
        Err(PluginExecutorError::PluginError(status))
            if status.value.code == RpcCode::InvalidArgument
                && status.value.message == "invalid state"
                && status.value.details == Some(serde_json::json!({ "kind": "invalid_state" }))
                && status.raw_bytes > 0
    ));

    let outcome = executor
        .invoke(
            invocation(
                tenant_id,
                user_id,
                instance,
                "panic_fault",
                serde_json::json!({}),
            ),
            Arc::new(MockCanopyPluginRuntime::new()),
        )
        .await;

    assert!(matches!(outcome, Err(PluginExecutorError::PluginFault(_))));
}

#[tokio::test]
async fn plugin_receives_instance_config_in_request_context() {
    let executor = executor();
    let tenant_id = TenantId::from(Uuid::from_u128(1));
    let user_id = UserId::from(Uuid::from_u128(5));
    let expected_config = serde_json::json!({
        "theme": "dark",
        "limit": 25
    });

    let mut instance = sample_instance(Uuid::from_u128(2).into());
    instance.config = expected_config.as_object().cloned().unwrap();

    let output = executor
        .invoke(
            invocation(
                tenant_id,
                user_id,
                instance,
                "config",
                serde_json::json!({}),
            ),
            Arc::new(MockCanopyPluginRuntime::new()),
        )
        .await
        .unwrap();

    assert_eq!(output.data.value, expected_config);
}

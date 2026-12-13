use std::{path::PathBuf, process::Command, sync::Arc, sync::OnceLock};

use axum::{
    Extension, Router,
    body::Body,
    http::{HeaderMap, Request, StatusCode, header},
};
use canopy_plugin_cache::MockPluginCache;
use canopy_protocol::rpc::{PluginStatus, RpcCode};
use canopy_server_event_bus::MockEventBus;
use canopy_server_repositories::plugin::{
    MockPluginRepository, MockPluginRepositoryTransaction, PluginRepositoryTransaction,
};
use canopy_services::authn::{SessionTokenConfig, SessionTokenIssuer};
use http_body_util::BodyExt;
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use serde_json::{Value, json};
use tower::ServiceExt;
use uuid::Uuid;

use super::*;
use canopy_server_repositories::plugin::{AccessMode, InstanceAccess};

const PRIVATE_KEY: &[u8] =
    include_bytes!("../../../canopy-services/src/authn/testdata/session_private.pem");
const PUBLIC_KEY: &[u8] =
    include_bytes!("../../../canopy-services/src/authn/testdata/session_public.pem");

const USER_ID: Uuid = Uuid::from_u128(4);

pub(in crate::routes) fn component() -> &'static Vec<u8> {
    static BYTES: OnceLock<Vec<u8>> = OnceLock::new();

    BYTES.get_or_init(|| {
        let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("canopy-services/tests/fixtures/async-plugin/Cargo.toml");

        let target = std::env::temp_dir().join("canopy-async-plugin-fixture");

        let output = Command::new(env!("CARGO"))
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
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );

        let path = target.join("async-plugin.wasm");

        let output = Command::new("wasm-tools")
            .args(["component", "new"])
            .arg(target.join("wasm32-unknown-unknown/debug/async_plugin_fixture.wasm"))
            .arg("-o")
            .arg(&path)
            .output()
            .unwrap();

        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );

        std::fs::read(path).unwrap()
    })
}

fn app(plugins: MockPluginRepository, cache: MockPluginCache) -> Router {
    let issuer = SessionTokenIssuer::new(
        SessionTokenConfig {
            issuer: "https://canopy.example".into(),
            audience: "canopy-web".into(),
            key_id: "test".into(),
            lifetime_seconds: 3600,
        },
        PRIVATE_KEY,
        PUBLIC_KEY,
    )
    .unwrap();

    let plugins = Arc::new(plugins);

    let authz = Arc::new(canopy_services::authz::AuthorizationService::new(
        Arc::new(canopy_server_repositories::users::MockUserRepository::new()),
        Arc::new(canopy_server_repositories::tenant::MockTenantRepository::new()),
        plugins.clone(),
    ));

    let rpc = PluginService::new(
        plugins,
        authz,
        Arc::new(cache),
        Arc::new(MockEventBus::new()),
    )
    .unwrap();

    router(Arc::new(rpc)).layer(Extension(Arc::new(issuer.verifier())))
}

fn token(user_id: Uuid) -> String {
    let now = time::OffsetDateTime::now_utc().unix_timestamp();
    let mut header = Header::new(Algorithm::EdDSA);
    header.typ = Some("canopy-session+jwt".into());
    header.kid = Some("test".into());

    encode(
        &header,
        &json!({
            "iss": "https://canopy.example",
            "aud": "canopy-web",
            "sub": format!("user:{user_id}"),
            "iat": now,
            "exp": now + 3600,
            "jti": Uuid::new_v4(),
            "tenant_id": "00000000-0000-0000-0000-000000000001",
            "identity_provider_issuer": "https://idp.example",
            "auth_time": now,
        }),
        &EncodingKey::from_ed_pem(PRIVATE_KEY).unwrap(),
    )
    .unwrap()
}

pub(in crate::routes) async fn call(
    app: Router,
    auth: Option<&str>,
    instance_id: &str,
    function: &str,
    data: Value,
) -> (StatusCode, HeaderMap, Vec<u8>) {
    let mut request = Request::builder()
        .method("POST")
        .uri(format!("/api/rpc/{instance_id}"))
        .header(header::CONTENT_TYPE, "application/json");

    if let Some(auth) = auth {
        request = request.header(header::AUTHORIZATION, format!("Bearer {auth}"));
    }

    let body = serde_json::to_vec(&json!({
        "request_id": Uuid::from_u128(3),
        "function": function,
        "data": data,
    }))
    .unwrap();

    let response = app
        .oneshot(request.body(Body::from(body)).unwrap())
        .await
        .unwrap();

    let status = response.status();
    let headers = response.headers().clone();

    let bytes = response
        .into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes()
        .to_vec();

    (status, headers, bytes)
}

fn instances() -> MockPluginRepository {
    let mut plugins = MockPluginRepository::new();

    plugins.expect_access_path().returning(|_, _, id| {
        Ok(vec![InstanceAccess {
            id,
            mode: AccessMode::Public,
            member: false,
        }])
    });

    plugins.expect_get_instance().returning(|tenant_id, id| {
        Ok(Some(
            serde_json::from_value(json!({
                "id": id,
                "tenant_id": tenant_id,
                "identity": {
                    "name": "canopy/hello_world",
                    "version": "1.0.0",
                },
                "config": {},
                "metadata": {},
                "created_at": "2026-11-13T00:00:00Z",
                "updated_at": "2026-11-13T00:00:00Z",
                "created_by": Uuid::from_u128(5),
                "updated_by": Uuid::from_u128(5),
            }))
            .unwrap(),
        ))
    });

    plugins.expect_begin_transaction().returning(|_, _| {
        let mut tx = MockPluginRepositoryTransaction::new();

        tx.expect_access().returning(|id, _| {
            Ok(vec![InstanceAccess {
                id,
                mode: AccessMode::Public,
                member: false,
            }])
        });

        tx.expect_commit().returning(|| Ok(()));
        tx.expect_rollback().returning(|| Ok(()));

        Ok(Box::new(tx) as Box<dyn PluginRepositoryTransaction>)
    });

    plugins
}

#[tokio::test]
async fn requires_authentication_and_valid_instance_before_repository_access() {
    let app = app(MockPluginRepository::new(), MockPluginCache::new());

    let (status, _, _) = call(
        app.clone(),
        None,
        &Uuid::from_u128(2).to_string(),
        "echo",
        Value::Null,
    )
    .await;

    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, _, _) = call(
        app.clone(),
        Some("invalid"),
        &Uuid::from_u128(2).to_string(),
        "echo",
        Value::Null,
    )
    .await;

    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, _, _) = call(app, Some(&token(USER_ID)), "invalid", "echo", Value::Null).await;

    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn authenticated_rpc_sets_status_headers_and_preserves_payloads() {
    let mut cache = MockPluginCache::new();

    cache.expect_open().returning(|identity, path| {
        assert_eq!(identity.name.as_str(), "canopy/hello_world");
        assert_eq!(path, &canopy_plugin_cache::PluginFilePath::server_module());

        Ok(Some(Box::new(std::io::Cursor::new(component().clone()))))
    });

    let app = app(instances(), cache);
    let instance_id = Uuid::from_u128(2).to_string();
    let data = json!({"message": "hello"});

    let (status, headers, body) = call(
        app.clone(),
        Some(&token(USER_ID)),
        &instance_id,
        "echo",
        data.clone(),
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers.get(RPC_STATUS_HEADER).unwrap(), "0");
    assert_eq!(headers.get(header::CACHE_CONTROL).unwrap(), "no-store");
    assert_eq!(serde_json::from_slice::<Value>(&body).unwrap(), data);

    let (status, headers, body) = call(
        app.clone(),
        Some(&token(USER_ID)),
        &instance_id,
        "app-error",
        Value::Null,
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers.get(RPC_STATUS_HEADER).unwrap(), "3");
    assert_eq!(headers.get(RPC_MESSAGE_HEADER).unwrap(), "invalid state");

    assert_eq!(
        serde_json::from_slice::<Value>(&body).unwrap(),
        json!({ "reason": "invalid_state" })
    );

    let (status, _, _) = call(
        app.clone(),
        Some(&token(USER_ID)),
        &instance_id,
        "runtime-error",
        Value::Null,
    )
    .await;

    assert_eq!(status, StatusCode::BAD_GATEWAY);

    for user_id in [USER_ID, Uuid::from_u128(5)] {
        let (status, headers, body) = call(
            app.clone(),
            Some(&token(user_id)),
            &instance_id,
            "request-context",
            json!({
                "tenant_id": Uuid::nil(),
                "user_id": Uuid::nil(),
                "instance_id": Uuid::nil(),
            }),
        )
        .await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(headers.get(RPC_STATUS_HEADER).unwrap(), "0");

        assert_eq!(
            serde_json::from_slice::<Value>(&body).unwrap(),
            json!({
                "tenant_id": Uuid::from_u128(1),
                "user_id": user_id,
                "instance_id": instance_id,
            })
        );
    }
}

#[tokio::test]
async fn unknown_instances_and_private_engine_errors_are_mapped_to_http_errors() {
    let mut missing = MockPluginRepository::new();

    missing.expect_access_path().returning(|_, _, _| Ok(vec![]));

    let (status, _, _) = call(
        app(missing, MockPluginCache::new()),
        Some(&token(USER_ID)),
        &Uuid::from_u128(2).to_string(),
        "echo",
        Value::Null,
    )
    .await;

    assert_eq!(status, StatusCode::BAD_REQUEST);

    let mut cache = MockPluginCache::new();

    cache.expect_open().returning(|_, _| {
        Err(canopy_plugin_cache::PluginCacheError::ProviderError(
            anyhow::anyhow!("private credentials"),
        ))
    });

    let (status, _, body) = call(
        app(instances(), cache),
        Some(&token(USER_ID)),
        &Uuid::from_u128(2).to_string(),
        "echo",
        Value::Null,
    )
    .await;

    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert!(!String::from_utf8_lossy(&body).contains("private credentials"));
}

#[test]
fn service_errors_map_to_http_statuses() {
    for (error, status) in [
        (PluginServiceError::Busy, StatusCode::SERVICE_UNAVAILABLE),
        (PluginServiceError::Timeout, StatusCode::GATEWAY_TIMEOUT),
        (
            PluginServiceError::PluginInstanceNotFound,
            StatusCode::BAD_REQUEST,
        ),
        (
            PluginServiceError::MissingServerModule,
            StatusCode::BAD_REQUEST,
        ),
        (
            PluginServiceError::PluginRuntimeError(anyhow::anyhow!("secret")),
            StatusCode::BAD_GATEWAY,
        ),
        (
            PluginServiceError::PluginError(PluginStatus::new(RpcCode::NotFound, "task not found")),
            StatusCode::OK,
        ),
    ] {
        let response = RpcHttpError::from(error).into_response();

        assert_eq!(response.status(), status);
    }
}

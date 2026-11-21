use std::{path::PathBuf, process::Command, sync::Arc, sync::OnceLock};

use async_trait::async_trait;
use axum::{
    Extension, Router,
    body::Body,
    http::{Request, StatusCode, header},
};
use canopy_plugin_cache::MockPluginCache;
use canopy_server_repositories::{
    object_store::{
        CompositeKey, Object, ObjectRepository, ObjectRepositoryError, Put, Query, Subscription,
    },
    plugin_instance::MockPluginInstanceRepository,
};
use canopy_services::auth::{SessionTokenConfig, SessionTokenIssuer};
use dioxus::server::{DioxusRouterExt, FullstackState};
use http_body_util::BodyExt;
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use serde_json::{Value, json};
use tower::ServiceExt;
use uuid::Uuid;

use super::*;

const PRIVATE_KEY: &[u8] =
    include_bytes!("../../../canopy-services/src/auth/testdata/session_private.pem");
const PUBLIC_KEY: &[u8] =
    include_bytes!("../../../canopy-services/src/auth/testdata/session_public.pem");

const USER_ID: Uuid = Uuid::from_u128(4);

struct UnusedObjects;

#[async_trait]
impl ObjectRepository for UnusedObjects {
    async fn put(&self, _: &str, _: Put) -> Result<Object, ObjectRepositoryError> {
        unreachable!()
    }
    async fn get(&self, _: &str, _: CompositeKey) -> Result<Option<Object>, ObjectRepositoryError> {
        unreachable!()
    }
    async fn query(&self, _: &str, _: Query) -> Result<Vec<Object>, ObjectRepositoryError> {
        unreachable!()
    }
    async fn live_query(
        &self,
        _: &str,
        _: Query,
    ) -> Result<Subscription<'_>, ObjectRepositoryError> {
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

fn component() -> &'static Vec<u8> {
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

fn app(instances: MockPluginInstanceRepository, cache: MockPluginCache) -> Router {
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

    let rpc = PluginService::new(
        Arc::new(instances),
        Arc::new(cache),
        Arc::new(UnusedObjects),
    )
    .unwrap();

    Router::new()
        .register_server_functions()
        .with_state(FullstackState::headless())
        .layer(Extension(Arc::new(issuer.verifier())))
        .layer(Extension(Arc::new(rpc)))
}

fn token(user_id: Uuid) -> String {
    let now = time::OffsetDateTime::now_utc().unix_timestamp();
    let mut header = Header::new(Algorithm::EdDSA);
    header.typ = Some("canopy-session+jwt".into());
    header.kid = Some("test".into());

    encode(
        &header,
        &json!({
            "iss": "https://canopy.example", "aud": "canopy-web",
            "sub": format!("user:{user_id}"),
            "iat": now, "exp": now + 3600, "jti": Uuid::new_v4(),
            "tenant_id": "00000000-0000-0000-0000-000000000001",
            "identity_provider_issuer": "https://idp.example", "auth_time": now,
        }),
        &EncodingKey::from_ed_pem(PRIVATE_KEY).unwrap(),
    )
    .unwrap()
}

async fn call(
    app: Router,
    auth: Option<&str>,
    instance: &str,
    function: &str,
    data: Value,
) -> (StatusCode, Value) {
    let envelope = RpcRequest {
        request_id: Uuid::from_u128(3),
        function: function.into(),
        data,
    };

    let mut request = Request::post("/api/rpc").header(header::CONTENT_TYPE, "application/json");

    if let Some(auth) = auth {
        request = request.header(header::AUTHORIZATION, format!("Bearer {auth}"));
    }

    let response = app
        .oneshot(
            request
                .body(Body::from(
                    serde_json::to_vec(&json!({ "instance_id": instance, "data": envelope }))
                        .unwrap(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();

    let status = response.status();
    let body = response.into_body().collect().await.unwrap().to_bytes();

    (status, serde_json::from_slice(&body).unwrap())
}

fn instances() -> MockPluginInstanceRepository {
    let mut instances = MockPluginInstanceRepository::new();

    instances.expect_get().returning(|tenant, id| {
        assert_eq!(tenant, Uuid::from_u128(1).into());
        assert_eq!(id, Uuid::from_u128(2).into());

        Ok(Some(
            serde_json::from_value(json!({
                "id": id,
                "identity": { "name": "canopy/hello_world", "version": "1.0" },
                "parent": null,
                "config": {},
                "created_at": "2026-11-13T00:00:00Z",
                "updated_at": "2026-11-13T00:00:00Z",
            }))
            .unwrap(),
        ))
    });

    instances
}

#[tokio::test]
async fn requires_authentication_and_valid_instance_before_repository_access() {
    let app = app(MockPluginInstanceRepository::new(), MockPluginCache::new());

    let (status, _) = call(
        app.clone(),
        None,
        &Uuid::from_u128(2).to_string(),
        "echo",
        Value::Null,
    )
    .await;

    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, _) = call(
        app.clone(),
        Some("invalid"),
        &Uuid::from_u128(2).to_string(),
        "echo",
        Value::Null,
    )
    .await;

    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, _) = call(app, Some(&token(USER_ID)), "invalid", "echo", Value::Null).await;

    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn authenticated_rpc_executes_the_selected_instance_and_preserves_the_envelope() {
    let mut cache = MockPluginCache::new();

    cache.expect_open().returning(|identity, path| {
        assert_eq!(identity.name.as_str(), "canopy/hello_world");
        assert_eq!(path, &canopy_plugin_cache::PluginFilePath::server_module());

        Ok(Some(Box::new(std::io::Cursor::new(component().clone()))))
    });

    let app = app(instances(), cache);
    let instance_id = Uuid::from_u128(2).to_string();

    for (function, code) in [("echo", 200), ("missing", 404), ("invalid-args", 400)] {
        let data = json!({"message": "hello"});

        let (status, body) = call(
            app.clone(),
            Some(&token(USER_ID)),
            &instance_id,
            function,
            data.clone(),
        )
        .await;

        assert_eq!(status, StatusCode::OK);

        let response: RpcResponse = serde_json::from_value(body).unwrap();

        assert_eq!(response.request_id, Uuid::from_u128(3));
        assert_eq!(response.code, Some(code));

        if code == 200 {
            assert_eq!(response.data, data);
        }
    }

    for user_id in [USER_ID, Uuid::from_u128(5)] {
        let (status, body) = call(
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
        assert_eq!(body["code"], 200);

        assert_eq!(
            body["data"],
            json!({
                "tenant_id": Uuid::from_u128(1),
                "user_id": user_id,
                "instance_id": instance_id,
            })
        );
    }
}

#[tokio::test]
async fn unknown_instances_and_private_engine_errors_are_mapped_to_rpc_responses() {
    let mut missing = MockPluginInstanceRepository::new();

    missing.expect_get().returning(|_, _| Ok(None));

    let (status, body) = call(
        app(missing, MockPluginCache::new()),
        Some(&token(USER_ID)),
        &Uuid::from_u128(2).to_string(),
        "echo",
        Value::Null,
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["code"], 404);

    let mut cache = MockPluginCache::new();

    cache.expect_open().returning(|_, _| {
        Err(canopy_plugin_cache::PluginCacheError::ProviderError(
            anyhow::anyhow!("private credentials"),
        ))
    });

    let (_, body) = call(
        app(instances(), cache),
        Some(&token(USER_ID)),
        &Uuid::from_u128(2).to_string(),
        "echo",
        Value::Null,
    )
    .await;

    assert_eq!(body["code"], 500);
    assert!(!body.to_string().contains("private credentials"));
}

#[test]
fn service_errors_map_to_transport_codes() {
    for (error, code) in [
        (PluginServiceError::Busy, 503),
        (PluginServiceError::Timeout, 504),
        (PluginServiceError::MissingServerModule, 404),
        (
            PluginServiceError::PluginRuntimeError(anyhow::anyhow!("secret")),
            500,
        ),
    ] {
        let (actual, message) = rpc_error(error);

        assert_eq!(actual, code);
        assert!(!message.contains("secret"));
    }
}

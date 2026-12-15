use std::sync::Arc;

use axum::{
    Extension, Router,
    body::Body,
    http::{HeaderMap, Request, StatusCode, header},
};
use canopy_protocol::{
    MethodDescriptor, ParameterSchema,
    rpc::{PluginStatus, RpcCode},
};
use canopy_server_event_bus::MockEventBus;
use canopy_server_repositories::plugin::{
    AccessMode, InstanceAccess, MockPluginRepository, MockPluginRepositoryTransaction,
    PluginRepositoryTransaction,
};
use canopy_services::{
    authn::{SessionTokenConfig, SessionTokenIssuer},
    rpc::{
        InvocationOutput, MockPluginExecutor, PluginData, PluginExecutorError, PluginServiceConfig,
    },
};
use http_body_util::BodyExt;
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use serde_json::{Value, json};
use tower::ServiceExt;
use uuid::Uuid;

use super::*;

const PRIVATE_KEY: &[u8] =
    include_bytes!("../../../../canopy-services/src/authn/testdata/session_private.pem");
const PUBLIC_KEY: &[u8] =
    include_bytes!("../../../../canopy-services/src/authn/testdata/session_public.pem");

const USER_ID: Uuid = Uuid::from_u128(4);

fn app(plugins: MockPluginRepository, executor: MockPluginExecutor) -> Router {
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
        Arc::new(MockEventBus::new()),
        Arc::new(executor),
        PluginServiceConfig::default(),
    );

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

async fn call(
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
    let app = app(MockPluginRepository::new(), MockPluginExecutor::new());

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
    let mut executor = MockPluginExecutor::new();

    executor
        .expect_invoke()
        .returning(|invocation, _| match invocation.function.as_str() {
            "echo" => {
                let value: Value = serde_json::from_str(&invocation.args).unwrap();
                let raw_bytes = invocation.args.len();

                Ok(InvocationOutput {
                    data: PluginData::new(value, raw_bytes),
                    events: PluginData::new(vec![], 0),
                })
            }
            "app-error" => Err(PluginExecutorError::PluginError(PluginData::new(
                PluginStatus {
                    code: RpcCode::InvalidArgument,
                    message: "invalid state".into(),
                    details: Some(json!({ "reason": "invalid_state" })),
                },
                26,
            ))),
            "runtime-error" => Err(PluginExecutorError::PluginFault(anyhow::anyhow!(
                "harness failure"
            ))),
            "request-context" => {
                let value = json!({
                    "tenant_id": invocation.tenant_id,
                    "user_id": invocation.user_id,
                    "instance_id": invocation.instance.id,
                });

                Ok(InvocationOutput {
                    data: PluginData::new(value, 128),
                    events: PluginData::new(vec![], 0),
                })
            }
            other => panic!("unexpected function: {other}"),
        });

    let app = app(instances(), executor);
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
        app(missing, MockPluginExecutor::new()),
        Some(&token(USER_ID)),
        &Uuid::from_u128(2).to_string(),
        "echo",
        Value::Null,
    )
    .await;

    assert_eq!(status, StatusCode::BAD_REQUEST);

    let mut executor = MockPluginExecutor::new();

    executor.expect_invoke().returning(|_, _| {
        Err(PluginExecutorError::Internal(anyhow::anyhow!(
            "private credentials"
        )))
    });

    let (status, _, body) = call(
        app(instances(), executor),
        Some(&token(USER_ID)),
        &Uuid::from_u128(2).to_string(),
        "echo",
        Value::Null,
    )
    .await;

    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert!(!String::from_utf8_lossy(&body).contains("private credentials"));
}

#[tokio::test]
async fn authenticated_describe_returns_manifest_and_rejects_unauthenticated() {
    let tenant_id = Uuid::from_u128(1);
    let instance_id = Uuid::from_u128(2);

    let mut plugins = MockPluginRepository::new();

    plugins.expect_access_path().returning(|_, _, id| {
        Ok(vec![InstanceAccess {
            id,
            mode: AccessMode::Public,
            member: false,
        }])
    });

    plugins.expect_get_instance().returning(move |tenant, id| {
        assert_eq!(tenant, tenant_id.into());

        let now = chrono::Utc::now();

        Ok(Some(canopy_protocol::PluginInstance {
            id,
            identity: canopy_protocol::PluginIdentity::new(
                canopy_protocol::PluginName::new("example/plugin").unwrap(),
                canopy_protocol::PluginVersion::new("1.0.0").unwrap(),
            ),
            parent: None,
            config: Default::default(),
            metadata: Default::default(),
            created_at: now,
            updated_at: now,
            created_by: USER_ID.into(),
            updated_by: USER_ID.into(),
        }))
    });

    let mut executor = MockPluginExecutor::new();

    executor.expect_describe().returning(|_| {
        Ok(PluginData::new(
            PluginApiManifest {
                description: Some("Async test fixture plugin".into()),
                methods: vec![MethodDescriptor {
                    name: "echo".into(),
                    description: Some("Echoes input arguments".into()),
                    input_schema: ParameterSchema::object(),
                }],
            },
            64,
        ))
    });

    let app = app(plugins, executor);

    let unauthenticated = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(format!("/api/rpc/{instance_id}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(unauthenticated.status(), StatusCode::UNAUTHORIZED);

    let response = app
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(format!("/api/rpc/{instance_id}"))
                .header(header::AUTHORIZATION, format!("Bearer {}", token(USER_ID)))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);

    assert_eq!(
        response.headers().get(header::CACHE_CONTROL).unwrap(),
        "no-store"
    );

    let body: Value =
        serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes()).unwrap();

    let plugin: canopy_api_client::types::PluginInstance =
        serde_json::from_value(body["plugin"].clone()).unwrap();

    assert_eq!(plugin.instance_id, instance_id);
    assert_eq!(plugin.name, "example/plugin");
    assert_eq!(plugin.version, "1.0.0");
    assert!(body.get("instance_id").is_none());
    assert_eq!(body["description"], "Async test fixture plugin");
    assert_eq!(body["methods"][0]["name"], "echo");
}

#[test]
fn service_errors_map_to_http_statuses() {
    for (error, status) in [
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
            PluginServiceError::PayloadTooLarge,
            StatusCode::PAYLOAD_TOO_LARGE,
        ),
        (
            PluginServiceError::PluginFault(anyhow::anyhow!("secret")),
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

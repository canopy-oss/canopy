use std::sync::Arc;

use crate::routes::extractors::{
    idempotency::IDEMPOTENCY_KEY_HEADER,
    session::tests::{cookie as token, scoped_tenant, verifier},
};
use axum::{
    Extension, Router,
    body::Body,
    http::{HeaderMap, Request, StatusCode, header},
};
use canopy_protocol::{
    MethodDescriptor, ParameterSchema, PluginApiManifest,
    rpc::{PluginStatus, RpcCode},
};
use canopy_server_repositories::{
    idempotency::{
        ClaimOutcome, IdempotencyRecord, IdempotencyResponse, IdempotencyScope, IdempotencyStatus,
        MockIdempotencyRepository,
    },
    plugin::{
        AccessMode, InstanceAccess, MockPluginRepository, MockPluginRepositoryTransaction,
        PluginRepositoryTransaction,
    },
};
use canopy_services::rpc::{
    InvocationOutput, MockPluginDescriber, MockPluginExecutor, PluginData, PluginExecutorError,
    PluginServiceConfig,
};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;
use uuid::Uuid;

use super::*;

const USER_ID: Uuid = Uuid::from_u128(4);

fn app(plugins: MockPluginRepository, executor: MockPluginExecutor) -> Router {
    app_with_describer(plugins, executor, MockPluginDescriber::new())
}

fn app_with_describer(
    plugins: MockPluginRepository,
    executor: MockPluginExecutor,
    describer: MockPluginDescriber,
) -> Router {
    let mut idempotency = MockIdempotencyRepository::new();

    idempotency
        .expect_claim()
        .returning(|_| Ok(ClaimOutcome::Acquired));

    idempotency.expect_complete().returning(|_, _, _| Ok(true));
    idempotency.expect_release().returning(|_, _| Ok(true));

    app_with_parts(plugins, idempotency, executor, describer)
}

fn app_with_idempotency(
    plugins: MockPluginRepository,
    idempotency: MockIdempotencyRepository,
    executor: MockPluginExecutor,
) -> Router {
    app_with_parts(plugins, idempotency, executor, MockPluginDescriber::new())
}

fn app_with_parts(
    plugins: MockPluginRepository,
    idempotency: MockIdempotencyRepository,
    executor: MockPluginExecutor,
    describer: MockPluginDescriber,
) -> Router {
    let plugins = Arc::new(plugins);
    let users = Arc::new(canopy_server_repositories::users::MockUserRepository::new());

    let authz = Arc::new(canopy_services::authz::AuthorizationService::new(
        users.clone(),
        Arc::new(canopy_server_repositories::tenant::MockTenantRepository::new()),
        plugins.clone(),
    ));

    let rpc = PluginService::new(
        plugins,
        Arc::new(idempotency),
        users,
        authz,
        Arc::new(executor),
        Arc::new(describer),
        None,
        PluginServiceConfig::default(),
    );

    axum::Router::from(router().with_state(Arc::new(rpc)))
        .layer(Extension(verifier()))
        .layer(Extension(scoped_tenant()))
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
        .header(header::CONTENT_TYPE, "application/json")
        .header(
            IDEMPOTENCY_KEY_HEADER,
            canopy_services::rpc::IdempotencyKey::generate().as_str(),
        );

    if let Some(auth) = auth {
        request = request.header(header::COOKIE, auth);
    }

    let body = serde_json::to_vec(&json!({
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
                "plugin": "@canopy/hello-world",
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

    plugins.expect_get_installed_plugin().returning(|_, name| {
        Ok(Some(canopy_server_repositories::plugin::InstalledPlugin {
            name: name.clone(),
            version: "1.0.0".parse().unwrap(),
            display_name: None,
            description: None,
            config_schema: None,
            digest: canopy_protocol::PluginDigest::new("a".repeat(64)).unwrap(),
            installed_at: chrono::Utc::now(),
            installed_by: USER_ID.into(),
        }))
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

        tx.expect_complete_idempotency_key()
            .returning(|_, _, _| Ok(true));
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
            "app-error-no-details" => Err(PluginExecutorError::PluginError(PluginData::new(
                PluginStatus::new(RpcCode::NotFound, "missing item"),
                12,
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
    assert_eq!(headers.get(header::CACHE_CONTROL).unwrap(), "no-store");

    assert_eq!(
        serde_json::from_slice::<Value>(&body).unwrap(),
        json!({ "status": "ok", "data": data })
    );

    let (status, _, body) = call(
        app.clone(),
        Some(&token(USER_ID)),
        &instance_id,
        "app-error",
        Value::Null,
    )
    .await;

    assert_eq!(status, StatusCode::OK);

    assert_eq!(
        serde_json::from_slice::<Value>(&body).unwrap(),
        json!({
            "status": "error",
            "error": {
                "code": "invalid_argument",
                "message": "invalid state",
                "details": { "reason": "invalid_state" },
            }
        })
    );

    let (status, _, body) = call(
        app.clone(),
        Some(&token(USER_ID)),
        &instance_id,
        "app-error-no-details",
        Value::Null,
    )
    .await;

    assert_eq!(status, StatusCode::OK);

    assert_eq!(
        serde_json::from_slice::<Value>(&body).unwrap(),
        json!({
            "status": "error",
            "error": {
                "code": "not_found",
                "message": "missing item",
            }
        })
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
        let (status, _, body) = call(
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

        assert_eq!(
            serde_json::from_slice::<Value>(&body).unwrap(),
            json!({
                "status": "ok",
                "data": {
                    "tenant_id": Uuid::from_u128(1),
                    "user_id": user_id,
                    "instance_id": instance_id,
                }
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

        Ok(Some(canopy_server_repositories::plugin::PluginInstance {
            id,
            plugin: canopy_protocol::PluginName::new("@example/plugin").unwrap(),
            parent: None,
            config: Default::default(),
            metadata: Default::default(),
            created_at: now,
            updated_at: now,
            created_by: USER_ID.into(),
            updated_by: USER_ID.into(),
        }))
    });

    plugins.expect_get_installed_plugin().returning(|_, name| {
        Ok(Some(canopy_server_repositories::plugin::InstalledPlugin {
            name: name.clone(),
            version: "1.0.0".parse().unwrap(),
            display_name: None,
            description: None,
            config_schema: None,
            digest: canopy_protocol::PluginDigest::new("a".repeat(64)).unwrap(),
            installed_at: chrono::Utc::now(),
            installed_by: USER_ID.into(),
        }))
    });

    let mut describer = MockPluginDescriber::new();

    describer.expect_describe().returning(|_| {
        Ok(PluginData::new(
            Arc::new(PluginApiManifest {
                description: Some("Async test fixture plugin".into()),
                config_schema: None,
                methods: vec![MethodDescriptor {
                    name: "echo".into(),
                    description: Some("Echoes input arguments".into()),
                    input_schema: ParameterSchema::object(),
                }],
                events: vec![],
            }),
            64,
        ))
    });

    let app = app_with_describer(plugins, MockPluginExecutor::new(), describer);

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
                .header(header::COOKIE, token(USER_ID))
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

    let described: canopy_api_client::types::DescribedPluginInstance =
        serde_json::from_value(body.clone()).unwrap();

    assert_eq!(described.plugin.instance_id, instance_id);
    assert_eq!(described.plugin.name, "@example/plugin");
    assert_eq!(described.plugin.version, "1.0.0");
    assert!(body.get("instance_id").is_none());

    assert_eq!(
        described.description.as_deref(),
        Some("Async test fixture plugin")
    );

    assert_eq!(described.methods.len(), 1);
    assert_eq!(described.methods[0].name, "echo");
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

#[tokio::test]
async fn rpc_accepts_valid_idempotency_key_header_and_rejects_invalid_headers() {
    let instance_id = Uuid::from_u128(2);

    let mut executor = MockPluginExecutor::new();

    executor.expect_invoke().once().returning(|_, _| {
        Ok(InvocationOutput {
            data: PluginData::new(json!({ "ok": true }), 11),
            events: PluginData::new(Vec::new(), 0),
        })
    });

    let valid_key = canopy_services::rpc::IdempotencyKey::generate().to_string();

    let response = app(instances(), executor)
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/rpc/{instance_id}"))
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::COOKIE, token(USER_ID))
                .header(IDEMPOTENCY_KEY_HEADER, &valid_key)
                .body(Body::from(
                    serde_json::to_vec(&json!({ "function": "ping", "data": {} })).unwrap(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);

    for invalid in ["", "has space", &"a".repeat(256)] {
        let mut plugins = MockPluginRepository::new();
        plugins.expect_access_path().never();

        let mut executor = MockPluginExecutor::new();
        executor.expect_invoke().never();

        let response = app(plugins, executor)
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/api/rpc/{instance_id}"))
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::COOKIE, token(USER_ID))
                    .header(IDEMPOTENCY_KEY_HEADER, invalid)
                    .body(Body::from(
                        serde_json::to_vec(&json!({ "function": "ping", "data": {} })).unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{invalid:?}");
    }

    let mut plugins = MockPluginRepository::new();
    plugins.expect_access_path().never();

    let mut executor = MockPluginExecutor::new();
    executor.expect_invoke().never();

    let duplicate_headers = app(plugins, executor)
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/rpc/{instance_id}"))
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::COOKIE, token(USER_ID))
                .header(IDEMPOTENCY_KEY_HEADER, "key-1")
                .header(IDEMPOTENCY_KEY_HEADER, "key-2")
                .body(Body::from(
                    serde_json::to_vec(&json!({ "function": "ping", "data": {} })).unwrap(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(duplicate_headers.status(), StatusCode::BAD_REQUEST);

    let mut plugins = MockPluginRepository::new();
    plugins.expect_access_path().never();

    let mut executor = MockPluginExecutor::new();
    executor.expect_invoke().never();

    let missing_header = app(plugins, executor)
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/rpc/{instance_id}"))
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::COOKIE, token(USER_ID))
                .body(Body::from(
                    serde_json::to_vec(&json!({ "function": "ping", "data": {} })).unwrap(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(missing_header.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn rpc_maps_idempotency_conflict_and_payload_mismatch() {
    let instance_id = Uuid::from_u128(10);
    let now = chrono::Utc::now();
    let payload = json!({ "title": "hello" });

    let mut conflict_repo = MockIdempotencyRepository::new();

    conflict_repo.expect_claim().once().returning(move |claim| {
        Ok(ClaimOutcome::Existing(IdempotencyRecord {
            scope: IdempotencyScope {
                tenant_id: claim.scope.tenant_id,
                user_id: claim.scope.user_id,
                plugin_instance_id: claim.scope.plugin_instance_id,
                key: claim.scope.key,
            },
            request_hash: claim.request_hash,
            status: IdempotencyStatus::Processing {
                lease_token: Uuid::new_v4(),
                locked_until: now + chrono::Duration::seconds(30),
            },
            created_at: now,
            expires_at: now + chrono::Duration::hours(24),
        }))
    });

    let mut conflict_executor = MockPluginExecutor::new();
    conflict_executor.expect_invoke().never();

    let (status, _, _) = call(
        app_with_idempotency(instances(), conflict_repo, conflict_executor),
        Some(&token(USER_ID)),
        &instance_id.to_string(),
        "create",
        payload.clone(),
    )
    .await;

    assert_eq!(status, StatusCode::CONFLICT);

    let mut mismatch_repo = MockIdempotencyRepository::new();

    mismatch_repo.expect_claim().once().returning(move |claim| {
        Ok(ClaimOutcome::Existing(IdempotencyRecord {
            scope: claim.scope,
            request_hash: vec![0; 32],
            status: IdempotencyStatus::Completed(IdempotencyResponse::Ok(json!({}))),
            created_at: now,
            expires_at: now + chrono::Duration::hours(24),
        }))
    });

    let mut mismatch_executor = MockPluginExecutor::new();
    mismatch_executor.expect_invoke().never();

    let (status, _, _) = call(
        app_with_idempotency(instances(), mismatch_repo, mismatch_executor),
        Some(&token(USER_ID)),
        &instance_id.to_string(),
        "create",
        payload,
    )
    .await;

    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn instance_user_batch_and_list_endpoints_return_sanitized_profiles() {
    use canopy_protocol::PluginPolicy;
    use canopy_server_repositories::users::{
        HumanDetails, MockUserRepository, User, UserDetails, UserPage, UserRole, UserStatus,
    };

    let instance_id = Uuid::new_v4();
    let human_id = canopy_protocol::UserId::from(Uuid::new_v4());
    let now = chrono::Utc::now();

    let human = User {
        id: human_id,
        display_name: "Alice".to_owned(),
        status: UserStatus::Active,
        role: UserRole::Owner,
        revision: 1,
        details: UserDetails::Human(HumanDetails {
            email: "alice@example.com".to_owned(),
            email_verified: true,
        }),
        created_at: now,
    };

    let mut plugins = MockPluginRepository::new();

    plugins.expect_access_path().returning(|_, _, id| {
        Ok(vec![InstanceAccess {
            id,
            mode: AccessMode::Public,
            member: false,
        }])
    });

    plugins.expect_get_instance().returning(move |_, id| {
        Ok(Some(canopy_server_repositories::plugin::PluginInstance {
            id,
            plugin: canopy_protocol::PluginName::new("@canopy/plugin-chat").unwrap(),
            parent: None,
            config: Default::default(),
            metadata: Default::default(),
            created_at: now,
            updated_at: now,
            created_by: USER_ID.into(),
            updated_by: USER_ID.into(),
        }))
    });

    plugins
        .expect_effective_policy()
        .times(1)
        .returning(|_, _| Ok(PluginPolicy::Public));

    let mut users = MockUserRepository::new();

    {
        let human = human.clone();
        users
            .expect_query()
            .times(1)
            .withf(|_, query| {
                query.ids.is_none()
                    && query.membership.is_none()
                    && query.search.as_deref() == Some("ali")
                    && query.kinds == vec![UserKind::Human, UserKind::Agent]
                    && query.limit.get() == 25
            })
            .returning(move |_, _| {
                Ok(UserPage {
                    users: vec![human.clone()],
                    next: None,
                })
            });
    }

    let plugins = Arc::new(plugins);
    let users = Arc::new(users);

    let authz = Arc::new(canopy_services::authz::AuthorizationService::new(
        users.clone(),
        Arc::new(canopy_server_repositories::tenant::MockTenantRepository::new()),
        plugins.clone(),
    ));

    let rpc = PluginService::new(
        plugins,
        Arc::new(MockIdempotencyRepository::new()),
        users,
        authz,
        Arc::new(MockPluginExecutor::new()),
        Arc::new(MockPluginDescriber::new()),
        None,
        PluginServiceConfig::default(),
    );

    let router = axum::Router::from(router().with_state(Arc::new(rpc)))
        .layer(Extension(verifier()))
        .layer(Extension(scoped_tenant()));

    let list_req = Request::builder()
        .method("GET")
        .uri(format!(
            "/api/rpc/{instance_id}/users?q=ali&kinds=human,agent&limit=25"
        ))
        .header(header::COOKIE, token(USER_ID))
        .body(Body::empty())
        .unwrap();

    let list_resp = router.oneshot(list_req).await.unwrap();
    assert_eq!(list_resp.status(), StatusCode::OK);

    let list_body: Value =
        serde_json::from_slice(&list_resp.into_body().collect().await.unwrap().to_bytes()).unwrap();

    assert_eq!(list_body["users"].as_array().unwrap().len(), 1);
    assert_eq!(list_body["users"][0]["display_name"], json!("Alice"));
    assert_eq!(list_body["users"][0]["email"], json!("alice@example.com"));
    assert!(list_body["users"][0].get("avatar_url").is_none());
}

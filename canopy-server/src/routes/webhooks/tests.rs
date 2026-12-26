use std::sync::Arc;

use axum::{
    Extension, Router,
    body::Body,
    http::{Request, StatusCode, header},
};
use canopy_protocol::{
    MethodDescriptor, ParameterSchema, PluginApiManifest, PluginInstanceId, SchemaType, TenantId,
    UserId, WebhookId,
    rpc::{PluginStatus, RpcCode},
};
use canopy_server_repositories::{
    plugin::PluginDescription,
    tenant::{AuthConfig, Tenant, TenantOidcConfig},
    users::{MockUserRepository, ServiceAccountDetails, User, UserDetails, UserRole, UserStatus},
    webhook::{MockWebhookRepository, Webhook},
};
use canopy_services::{
    authn::{ActiveAccount, oauth::PublicOrigin},
    rpc::{DescribedPluginInstance, PluginServiceError},
    token::{MockTokenFactory, PublicToken, SecretToken},
    webhook::{
        MockWebhookAccountVerifier, MockWebhookAuthorizer, MockWebhookPluginInvoker, WebhookService,
    },
};
use chrono::Utc;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;
use uuid::Uuid;

use crate::routes::extractors::session::tests::{cookie as token, scoped_tenant, verifier};

use super::*;

const TENANT_ID: Uuid = Uuid::from_u128(1);
const ADMIN_ID: Uuid = Uuid::from_u128(4);
const SERVICE_ACCOUNT_ID: Uuid = Uuid::from_u128(20);
const INSTANCE_ID: Uuid = Uuid::from_u128(30);

fn sample_service_account() -> User {
    User {
        id: UserId::from(SERVICE_ACCOUNT_ID),
        display_name: "Deploy Bot".into(),
        status: UserStatus::Active,
        role: UserRole::Member,
        revision: 1,
        details: UserDetails::ServiceAccount(ServiceAccountDetails {
            description: None,
            created_by: Some(UserId::from(ADMIN_ID)),
        }),
        created_at: Utc::now(),
    }
}

fn sample_active_account() -> ActiveAccount {
    ActiveAccount {
        tenant: Tenant {
            id: TenantId::from(TENANT_ID),
            slug: "acme".parse().unwrap(),
            auth: AuthConfig::Oidc(TenantOidcConfig {
                issuer_url: "https://idp.example.com".into(),
                client_id: "canopy".into(),
                client_secret: "secret".into(),
                redirect_uri: "https://canopy.example.com/auth/callback".into(),
                max_age_seconds: None,
            }),
            root_plugin_instance: uuid::Uuid::nil().into(),
        },
        user: sample_service_account(),
    }
}

fn sample_described_instance() -> DescribedPluginInstance {
    DescribedPluginInstance {
        plugin: PluginDescription {
            instance_id: PluginInstanceId::from(INSTANCE_ID),
            name: "@canopy/plugin-todo".parse().unwrap(),
            version: "0.1.0".parse().unwrap(),
        },
        manifest: Arc::new(PluginApiManifest {
            description: Some("Todo plugin".into()),
            config_schema: None,
            events: vec![],
            methods: vec![MethodDescriptor {
                name: "create".into(),
                description: None,
                input_schema: ParameterSchema {
                    schema_type: SchemaType::Object,
                    description: None,
                    format: None,
                    minimum: None,
                    maximum: None,
                    items: None,
                    properties: Default::default(),
                    required: vec![],
                    additional_properties: None,
                    enum_values: vec![],
                    one_of: vec![],
                },
            }],
        }),
    }
}

fn build_service(
    webhooks: MockWebhookRepository,
    users: MockUserRepository,
    authz: MockWebhookAuthorizer,
    plugins: MockWebhookPluginInvoker,
    accounts: MockWebhookAccountVerifier,
    tokens: MockTokenFactory,
) -> Arc<WebhookService> {
    let origin: PublicOrigin = "https://canopy.example.com".parse().unwrap();

    Arc::new(WebhookService::new(
        Arc::new(webhooks),
        Arc::new(users),
        Arc::new(authz),
        Arc::new(plugins),
        Arc::new(accounts),
        Arc::new(tokens),
        Some(origin),
    ))
}

fn management_app(service: Arc<WebhookService>) -> Router {
    axum::Router::from(router().with_state(service))
        .layer(Extension(verifier()))
        .layer(Extension(scoped_tenant()))
}

#[tokio::test]
async fn management_endpoints_create_list_and_delete_webhooks() {
    let webhook_id = WebhookId::from(Uuid::from_u128(99));

    let mut authz = MockWebhookAuthorizer::new();

    authz
        .expect_authorize_tenant_manager()
        .returning(|_, _| Ok(()));

    let mut users = MockUserRepository::new();

    users
        .expect_get()
        .returning(|_, _| Ok(Some(sample_service_account())));

    let mut plugins = MockWebhookPluginInvoker::new();

    plugins
        .expect_describe_instance()
        .times(1)
        .returning(|_, _| Ok(sample_described_instance()));

    let mut webhooks = MockWebhookRepository::new();

    webhooks.expect_create().times(1).returning(Ok);

    webhooks
        .expect_list_for_user()
        .times(1)
        .returning(move |tenant_id, user_id| {
            Ok(vec![Webhook {
                id: webhook_id,
                tenant_id,
                user_id,
                plugin_instance_id: PluginInstanceId::from(INSTANCE_ID),
                function: "create".into(),
                name: "GitHub Hook".into(),
                token_prefix: "cwh_12345678".into(),
                token_hash: vec![1, 2, 3],
                expires_at: None,
                last_used_at: None,
                created_at: Utc::now(),
                created_by: Some(UserId::from(ADMIN_ID)),
            }])
        });

    webhooks
        .expect_delete()
        .withf(move |_, _, id| *id == webhook_id)
        .times(1)
        .returning(|_, _, _| Ok(true));

    let mut tokens = MockTokenFactory::new();

    tokens.expect_generate().times(1).returning(|_| {
        (
            SecretToken::new("cwh_route_created_secret"),
            PublicToken {
                prefix: "cwh_route_cr".into(),
                hash: vec![1, 2, 3],
            },
        )
    });

    let service = build_service(
        webhooks,
        users,
        authz,
        plugins,
        MockWebhookAccountVerifier::new(),
        tokens,
    );

    let app = management_app(service);
    let auth = token(ADMIN_ID);

    let unauthenticated = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(format!(
                    "/api/service-accounts/{SERVICE_ACCOUNT_ID}/webhooks"
                ))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(unauthenticated.status(), StatusCode::UNAUTHORIZED);

    let create_response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!(
                    "/api/service-accounts/{SERVICE_ACCOUNT_ID}/webhooks"
                ))
                .header(header::COOKIE, &auth)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::to_vec(&json!({
                        "name": "GitHub Hook",
                        "plugin_instance_id": INSTANCE_ID,
                        "function": "create",
                    }))
                    .unwrap(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(create_response.status(), StatusCode::CREATED);

    let body = create_response
        .into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes();

    let created: CreatedWebhookResponse = serde_json::from_slice(&body).unwrap();

    assert_eq!(created.token, "cwh_route_created_secret");
    assert_eq!(
        created.url,
        "https://canopy.example.com/webhooks/cwh_route_created_secret"
    );

    let list_response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(format!(
                    "/api/service-accounts/{SERVICE_ACCOUNT_ID}/webhooks"
                ))
                .header(header::COOKIE, &auth)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(list_response.status(), StatusCode::OK);

    let list_body = list_response
        .into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes();

    let listed: WebhookListResponse = serde_json::from_slice(&list_body).unwrap();

    assert_eq!(listed.webhooks.len(), 1);
    assert_eq!(listed.webhooks[0].id, webhook_id);

    let delete_response = app
        .oneshot(
            Request::builder()
                .method("DELETE")
                .uri(format!(
                    "/api/service-accounts/{SERVICE_ACCOUNT_ID}/webhooks/{webhook_id}"
                ))
                .header(header::COOKIE, &auth)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(delete_response.status(), StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn trigger_endpoint_accepts_json_and_empty_body_and_maps_errors() {
    let raw_token = "cwh_trigger_route_test_token_12345";
    let token_hash = vec![9, 9, 9];

    let stored = Webhook {
        id: WebhookId::from(Uuid::from_u128(77)),
        tenant_id: TenantId::from(TENANT_ID),
        user_id: UserId::from(SERVICE_ACCOUNT_ID),
        plugin_instance_id: PluginInstanceId::from(INSTANCE_ID),
        function: "create".into(),
        name: "Hook".into(),
        token_prefix: "cwh_trigger_".into(),
        token_hash: token_hash.clone(),
        expires_at: None,
        last_used_at: None,
        created_at: Utc::now(),
        created_by: Some(UserId::from(ADMIN_ID)),
    };

    let mut webhooks = MockWebhookRepository::new();

    webhooks.expect_find_by_hash().returning(move |hash| {
        if hash == token_hash.as_slice() {
            Ok(Some(stored.clone()))
        } else {
            Ok(None)
        }
    });

    webhooks
        .expect_touch_last_used()
        .returning(|_, _, _| Ok(()));

    let mut accounts = MockWebhookAccountVerifier::new();

    accounts
        .expect_verify()
        .returning(|_, _| Ok(Some(sample_active_account())));

    let mut plugins = MockWebhookPluginInvoker::new();

    plugins.expect_execute_rpc().returning(|_, _, request, _| {
        if request.data == json!({}) {
            return Err(PluginServiceError::PluginError(PluginStatus::new(
                RpcCode::InvalidArgument,
                "title is required",
            )));
        }

        if request.data == json!({ "timeout": true }) {
            return Err(PluginServiceError::Timeout);
        }

        Ok(json!({ "ok": true }))
    });

    let mut tokens = MockTokenFactory::new();

    tokens
        .expect_matches()
        .returning(|prefix, raw| raw.starts_with(prefix));

    tokens.expect_hash().returning(move |raw| {
        if raw == raw_token {
            vec![9, 9, 9]
        } else {
            vec![0]
        }
    });

    let app = trigger_router(build_service(
        webhooks,
        MockUserRepository::new(),
        MockWebhookAuthorizer::new(),
        plugins,
        accounts,
        tokens,
    ));

    let ok_response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/webhooks/{raw_token}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"title":"Ship it"}"#))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(ok_response.status(), StatusCode::OK);
    assert_eq!(
        ok_response.headers().get(header::CACHE_CONTROL).unwrap(),
        "no-store"
    );

    let ok_body: Value =
        serde_json::from_slice(&ok_response.into_body().collect().await.unwrap().to_bytes())
            .unwrap();

    assert_eq!(ok_body, json!({ "ok": true }));

    let empty_body_response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/webhooks/{raw_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(empty_body_response.status(), StatusCode::BAD_REQUEST);

    let err_body: ErrorResponse = serde_json::from_slice(
        &empty_body_response
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes(),
    )
    .unwrap();

    assert_eq!(err_body.code, 400);
    assert_eq!(err_body.message, "title is required");

    let timeout_response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/webhooks/{raw_token}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"timeout":true}"#))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(timeout_response.status(), StatusCode::GATEWAY_TIMEOUT);

    let unsupported_media = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/webhooks/{raw_token}"))
                .header(header::CONTENT_TYPE, "text/plain")
                .body(Body::from("hello"))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(
        unsupported_media.status(),
        StatusCode::UNSUPPORTED_MEDIA_TYPE
    );

    let not_found = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/webhooks/cwh_unknown_token")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from("{}"))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(not_found.status(), StatusCode::NOT_FOUND);
}

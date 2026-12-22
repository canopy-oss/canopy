use std::sync::Arc;

use canopy_protocol::{
    ApiScope, MethodDescriptor, ParameterSchema, PluginApiManifest, PluginInstanceId, SchemaType,
    TenantId, UserId, WebhookId,
    rpc::{PluginStatus, RpcCode},
};
use canopy_server_repositories::{
    plugin::PluginDescription,
    tenant::{AuthConfig, Tenant, TenantOidcConfig},
    users::{
        HumanDetails, MockUserRepository, ServiceAccountDetails, User, UserDetails, UserRole,
        UserStatus,
    },
    webhook::{MockWebhookRepository, Webhook},
};
use chrono::{Duration, Utc};
use serde_json::json;
use uuid::Uuid;

use crate::{
    authn::{ActiveAccount, AuthenticatedPrincipal, oauth::PublicOrigin},
    rpc::{DescribedPluginInstance, IdempotencyKey, PluginServiceError},
    token::{MockTokenFactory, PublicToken, SecretToken},
    webhook::{
        CreateWebhook, MockWebhookAccountVerifier, MockWebhookAuthorizer, MockWebhookPluginInvoker,
        WebhookService, WebhookServiceError, WebhookToken,
    },
};

fn tenant_id() -> TenantId {
    TenantId::from(Uuid::from_u128(1))
}

fn admin_id() -> UserId {
    UserId::from(Uuid::from_u128(10))
}

fn service_account_id() -> UserId {
    UserId::from(Uuid::from_u128(20))
}

fn instance_id() -> PluginInstanceId {
    PluginInstanceId::from(Uuid::from_u128(30))
}

fn admin_principal() -> AuthenticatedPrincipal {
    AuthenticatedPrincipal::session(tenant_id(), admin_id(), Uuid::from_u128(99))
}

fn sample_service_account(status: UserStatus) -> User {
    User {
        id: service_account_id(),
        display_name: "Deploy Bot".into(),
        status,
        role: UserRole::Member,
        revision: 1,
        details: UserDetails::ServiceAccount(ServiceAccountDetails {
            description: None,
            created_by: Some(admin_id()),
        }),
        created_at: Utc::now(),
    }
}

fn sample_active_account() -> ActiveAccount {
    ActiveAccount {
        tenant: Tenant {
            id: tenant_id(),
            slug: "acme".parse().unwrap(),
            auth: AuthConfig::Oidc(TenantOidcConfig {
                issuer_url: "https://idp.example.com".into(),
                client_id: "canopy".into(),
                client_secret: "secret".into(),
                redirect_uri: "https://canopy.example.com/auth/callback".into(),
                max_age_seconds: None,
            }),
            root_plugin_instance: None,
        },
        user: sample_service_account(UserStatus::Active),
    }
}

fn sample_described_instance() -> DescribedPluginInstance {
    DescribedPluginInstance {
        plugin: PluginDescription {
            instance_id: instance_id(),
            name: "canopy/todo".parse().unwrap(),
            version: "0.1.0".parse().unwrap(),
        },
        manifest: Arc::new(PluginApiManifest {
            description: Some("Todo plugin".into()),
            config_schema: None,
            events: vec![],
            methods: vec![MethodDescriptor {
                name: "create".into(),
                description: Some("Create a todo".into()),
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
    public_origin: Option<PublicOrigin>,
) -> WebhookService {
    WebhookService::new(
        Arc::new(webhooks),
        Arc::new(users),
        Arc::new(authz),
        Arc::new(plugins),
        Arc::new(accounts),
        Arc::new(tokens),
        public_origin,
    )
}

#[tokio::test]
async fn creates_webhook_with_origin_url_and_validates_manifest_method() {
    let mut authz = MockWebhookAuthorizer::new();

    authz
        .expect_authorize_tenant_manager()
        .withf(|_, scope| *scope == ApiScope::AdminWrite)
        .times(1)
        .returning(|_, _| Ok(()));

    let mut users = MockUserRepository::new();

    users
        .expect_get()
        .times(1)
        .returning(|_, _| Ok(Some(sample_service_account(UserStatus::Active))));

    let mut plugins = MockWebhookPluginInvoker::new();

    plugins
        .expect_describe_instance()
        .times(1)
        .returning(|principal, id| {
            assert_eq!(principal.user_id, service_account_id());
            assert_eq!(id, instance_id());

            Ok(sample_described_instance())
        });

    let mut webhooks = MockWebhookRepository::new();

    webhooks.expect_create().times(1).returning(|webhook| {
        assert_eq!(webhook.token_prefix, "cwh_mock_sec");
        assert_eq!(webhook.token_hash, vec![1, 2, 3]);

        Ok(webhook)
    });

    let mut tokens = MockTokenFactory::new();

    tokens
        .expect_generate()
        .withf(|prefix| prefix == "cwh_")
        .times(1)
        .returning(|_| {
            (
                SecretToken::new("cwh_mock_secret_token"),
                PublicToken {
                    prefix: "cwh_mock_sec".into(),
                    hash: vec![1, 2, 3],
                },
            )
        });

    let origin: PublicOrigin = "https://canopy.example.com".parse().unwrap();

    let service = build_service(
        webhooks,
        users,
        authz,
        plugins,
        MockWebhookAccountVerifier::new(),
        tokens,
        Some(origin),
    );

    let issued = service
        .create_service_account_webhook(
            &admin_principal(),
            service_account_id(),
            CreateWebhook {
                name: "GitHub Hook".parse().unwrap(),
                plugin_instance_id: instance_id(),
                function: "create".into(),
                expires_at: None,
            },
        )
        .await
        .unwrap();

    assert_eq!(issued.token.as_str(), "cwh_mock_secret_token");
    assert_eq!(
        issued.url,
        "https://canopy.example.com/webhooks/cwh_mock_secret_token"
    );
    assert_eq!(format!("{:?}", issued.token), "WebhookToken([redacted])");
    assert_eq!(issued.summary.token_prefix, "cwh_mock_sec");
    assert_eq!(issued.summary.function, "create");
    assert_eq!(issued.summary.plugin_instance_id, instance_id());
    assert_eq!(issued.summary.created_by, Some(admin_id()));
}

#[tokio::test]
async fn create_rejects_unknown_function_and_inactive_service_account() {
    let mut authz = MockWebhookAuthorizer::new();

    authz
        .expect_authorize_tenant_manager()
        .returning(|_, _| Ok(()));

    let mut users = MockUserRepository::new();

    users
        .expect_get()
        .returning(|_, _| Ok(Some(sample_service_account(UserStatus::Active))));

    let mut plugins = MockWebhookPluginInvoker::new();

    plugins
        .expect_describe_instance()
        .times(1)
        .returning(|_, _| Ok(sample_described_instance()));

    let service = build_service(
        MockWebhookRepository::new(),
        users,
        authz,
        plugins,
        MockWebhookAccountVerifier::new(),
        MockTokenFactory::new(),
        None,
    );

    let err = service
        .create_service_account_webhook(
            &admin_principal(),
            service_account_id(),
            CreateWebhook {
                name: "Bad Fn".parse().unwrap(),
                plugin_instance_id: instance_id(),
                function: "nonexistent".into(),
                expires_at: None,
            },
        )
        .await
        .unwrap_err();

    assert!(matches!(err, WebhookServiceError::FunctionNotFound));

    let mut inactive_authz = MockWebhookAuthorizer::new();

    inactive_authz
        .expect_authorize_tenant_manager()
        .returning(|_, _| Ok(()));

    let mut inactive_users = MockUserRepository::new();

    inactive_users
        .expect_get()
        .returning(|_, _| Ok(Some(sample_service_account(UserStatus::Inactive))));

    let service = build_service(
        MockWebhookRepository::new(),
        inactive_users,
        inactive_authz,
        MockWebhookPluginInvoker::new(),
        MockWebhookAccountVerifier::new(),
        MockTokenFactory::new(),
        None,
    );

    let err = service
        .create_service_account_webhook(
            &admin_principal(),
            service_account_id(),
            CreateWebhook {
                name: "Inactive SA".parse().unwrap(),
                plugin_instance_id: instance_id(),
                function: "create".into(),
                expires_at: None,
            },
        )
        .await
        .unwrap_err();

    assert!(matches!(err, WebhookServiceError::InactiveServiceAccount));
}

#[tokio::test]
async fn invoke_executes_rpc_and_touches_last_used() {
    let raw_token = "cwh_test_valid_webhook_token_123456";
    let token_hash = vec![10, 20, 30];
    let webhook_id = WebhookId::from(Uuid::from_u128(55));

    let stored = Webhook {
        id: webhook_id,
        tenant_id: tenant_id(),
        user_id: service_account_id(),
        plugin_instance_id: instance_id(),
        function: "create".into(),
        name: "Hook".into(),
        token_prefix: "cwh_test_val".into(),
        token_hash: token_hash.clone(),
        expires_at: Some(Utc::now() + Duration::hours(1)),
        last_used_at: None,
        created_at: Utc::now(),
        created_by: Some(admin_id()),
    };

    let mut webhooks = MockWebhookRepository::new();

    webhooks
        .expect_find_by_hash()
        .withf(move |hash| hash == token_hash.as_slice())
        .times(1)
        .returning(move |_| Ok(Some(stored.clone())));

    webhooks
        .expect_touch_last_used()
        .times(1)
        .returning(|_, _, _| Ok(()));

    let mut accounts = MockWebhookAccountVerifier::new();

    accounts
        .expect_verify()
        .times(1)
        .returning(|_, _| Ok(Some(sample_active_account())));

    let mut plugins = MockWebhookPluginInvoker::new();

    plugins
        .expect_execute_rpc()
        .times(1)
        .returning(|principal, id, req, key| {
            assert_eq!(principal.user_id, service_account_id());
            assert_eq!(id, instance_id());
            assert_eq!(req.function, "create");
            assert_eq!(req.data, json!({ "title": "hello" }));
            assert_eq!(key.as_str(), "wh-key-1");

            Ok(json!({ "id": "task-1" }))
        });

    let mut tokens = MockTokenFactory::new();

    tokens
        .expect_matches()
        .withf(move |prefix, raw| prefix == "cwh_" && raw == raw_token)
        .times(1)
        .returning(|_, _| true);

    tokens
        .expect_hash()
        .withf(move |raw| raw == raw_token)
        .times(1)
        .returning(|_| vec![10, 20, 30]);

    let service = build_service(
        webhooks,
        MockUserRepository::new(),
        MockWebhookAuthorizer::new(),
        plugins,
        accounts,
        tokens,
        None,
    );

    let response = service
        .invoke(
            &WebhookToken::new(raw_token),
            json!({ "title": "hello" }),
            IdempotencyKey::try_from("wh-key-1").unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response, json!({ "id": "task-1" }));
}

#[tokio::test]
async fn invoke_returns_not_found_for_invalid_prefix_and_propagates_plugin_error() {
    let mut unmatched_tokens = MockTokenFactory::new();

    unmatched_tokens
        .expect_matches()
        .withf(|prefix, raw| prefix == "cwh_" && raw == "not-a-webhook")
        .times(1)
        .returning(|_, _| false);

    let service = build_service(
        MockWebhookRepository::new(),
        MockUserRepository::new(),
        MockWebhookAuthorizer::new(),
        MockWebhookPluginInvoker::new(),
        MockWebhookAccountVerifier::new(),
        unmatched_tokens,
        None,
    );

    let err = service
        .invoke(
            &WebhookToken::new("not-a-webhook"),
            json!({}),
            IdempotencyKey::try_from("wh-key-2").unwrap(),
        )
        .await
        .unwrap_err();

    assert!(matches!(err, WebhookServiceError::WebhookNotFound));

    let raw_token = "cwh_test_plugin_err_token_123456";

    let stored = Webhook {
        id: WebhookId::from(Uuid::from_u128(56)),
        tenant_id: tenant_id(),
        user_id: service_account_id(),
        plugin_instance_id: instance_id(),
        function: "create".into(),
        name: "Hook".into(),
        token_prefix: "cwh_test_plu".into(),
        token_hash: vec![40, 50, 60],
        expires_at: None,
        last_used_at: None,
        created_at: Utc::now(),
        created_by: Some(admin_id()),
    };

    let mut webhooks = MockWebhookRepository::new();

    webhooks
        .expect_find_by_hash()
        .times(1)
        .returning(move |_| Ok(Some(stored.clone())));

    webhooks
        .expect_touch_last_used()
        .times(1)
        .returning(|_, _, _| Ok(()));

    let mut accounts = MockWebhookAccountVerifier::new();

    accounts
        .expect_verify()
        .times(1)
        .returning(|_, _| Ok(Some(sample_active_account())));

    let mut plugins = MockWebhookPluginInvoker::new();

    plugins
        .expect_execute_rpc()
        .times(1)
        .returning(|_, _, _, _| {
            Err(PluginServiceError::PluginError(PluginStatus::new(
                RpcCode::InvalidArgument,
                "missing title",
            )))
        });

    let mut tokens = MockTokenFactory::new();

    tokens
        .expect_matches()
        .withf(move |prefix, raw| prefix == "cwh_" && raw == raw_token)
        .times(1)
        .returning(|_, _| true);

    tokens
        .expect_hash()
        .withf(move |raw| raw == raw_token)
        .times(1)
        .returning(|_| vec![40, 50, 60]);

    let service = build_service(
        webhooks,
        MockUserRepository::new(),
        MockWebhookAuthorizer::new(),
        plugins,
        accounts,
        tokens,
        None,
    );

    let err = service
        .invoke(
            &WebhookToken::new(raw_token),
            json!({}),
            IdempotencyKey::try_from("wh-key").unwrap(),
        )
        .await
        .unwrap_err();

    assert!(matches!(
        err,
        WebhookServiceError::PluginError(status)
            if status.code == RpcCode::InvalidArgument && status.message == "missing title"
    ));
}

#[tokio::test]
async fn create_list_and_delete_enforce_authz_service_account_kind_expiration_and_not_found() {
    let mut forbidden_authz = MockWebhookAuthorizer::new();

    forbidden_authz
        .expect_authorize_tenant_manager()
        .times(1)
        .returning(|_, _| Err(crate::authz::AuthorizationError::Forbidden));

    let service = build_service(
        MockWebhookRepository::new(),
        MockUserRepository::new(),
        forbidden_authz,
        MockWebhookPluginInvoker::new(),
        MockWebhookAccountVerifier::new(),
        MockTokenFactory::new(),
        None,
    );

    let err = service
        .list_service_account_webhooks(&admin_principal(), service_account_id())
        .await
        .unwrap_err();

    assert!(matches!(err, WebhookServiceError::Forbidden));

    let human = User {
        id: service_account_id(),
        display_name: "Human".into(),
        status: UserStatus::Active,
        role: UserRole::Member,
        revision: 1,
        details: UserDetails::Human(HumanDetails {
            email: "human@example.com".into(),
            email_verified: true,
            avatar_url: None,
        }),
        created_at: Utc::now(),
    };

    let mut authz = MockWebhookAuthorizer::new();

    authz
        .expect_authorize_tenant_manager()
        .returning(|_, _| Ok(()));

    let mut human_users = MockUserRepository::new();

    human_users
        .expect_get()
        .returning(move |_, _| Ok(Some(human.clone())));

    let service = build_service(
        MockWebhookRepository::new(),
        human_users,
        authz,
        MockWebhookPluginInvoker::new(),
        MockWebhookAccountVerifier::new(),
        MockTokenFactory::new(),
        None,
    );

    let err = service
        .list_service_account_webhooks(&admin_principal(), service_account_id())
        .await
        .unwrap_err();

    assert!(matches!(err, WebhookServiceError::NotFound));

    let mut authz = MockWebhookAuthorizer::new();

    authz
        .expect_authorize_tenant_manager()
        .returning(|_, _| Ok(()));

    let mut users = MockUserRepository::new();

    users
        .expect_get()
        .returning(|_, _| Ok(Some(sample_service_account(UserStatus::Active))));

    let mut webhooks = MockWebhookRepository::new();

    webhooks
        .expect_list_for_user()
        .times(1)
        .returning(|_, _| Ok(vec![]));

    webhooks
        .expect_delete()
        .times(1)
        .returning(|_, _, _| Ok(false));

    let service = build_service(
        webhooks,
        users,
        authz,
        MockWebhookPluginInvoker::new(),
        MockWebhookAccountVerifier::new(),
        MockTokenFactory::new(),
        None,
    );

    assert!(
        service
            .list_service_account_webhooks(&admin_principal(), service_account_id())
            .await
            .unwrap()
            .is_empty()
    );

    let err = service
        .delete_service_account_webhook(
            &admin_principal(),
            service_account_id(),
            WebhookId::from(Uuid::from_u128(123)),
        )
        .await
        .unwrap_err();

    assert!(matches!(err, WebhookServiceError::WebhookNotFound));

    let err = service
        .create_service_account_webhook(
            &admin_principal(),
            service_account_id(),
            CreateWebhook {
                name: "Past".parse().unwrap(),
                plugin_instance_id: instance_id(),
                function: "create".into(),
                expires_at: Some(Utc::now() - Duration::minutes(1)),
            },
        )
        .await
        .unwrap_err();

    assert!(matches!(err, WebhookServiceError::InvalidExpiration));
}

#[tokio::test]
async fn invoke_rejects_expired_inactive_and_unauthorized_without_touching_last_used() {
    let raw_token = "cwh_expired_or_unauthorized_token";

    let expired_webhook = Webhook {
        id: WebhookId::from(Uuid::from_u128(61)),
        tenant_id: tenant_id(),
        user_id: service_account_id(),
        plugin_instance_id: instance_id(),
        function: "create".into(),
        name: "Expired".into(),
        token_prefix: "cwh_expired_".into(),
        token_hash: vec![1],
        expires_at: Some(Utc::now() - Duration::seconds(1)),
        last_used_at: None,
        created_at: Utc::now(),
        created_by: None,
    };

    let mut webhooks = MockWebhookRepository::new();

    webhooks
        .expect_find_by_hash()
        .times(1)
        .returning(move |_| Ok(Some(expired_webhook.clone())));

    let mut tokens = MockTokenFactory::new();

    tokens.expect_matches().returning(|_, _| true);
    tokens.expect_hash().returning(|_| vec![1]);

    let service = build_service(
        webhooks,
        MockUserRepository::new(),
        MockWebhookAuthorizer::new(),
        MockWebhookPluginInvoker::new(),
        MockWebhookAccountVerifier::new(),
        tokens,
        None,
    );

    let err = service
        .invoke(
            &WebhookToken::new(raw_token),
            json!({}),
            IdempotencyKey::try_from("wh-key").unwrap(),
        )
        .await
        .unwrap_err();

    assert!(matches!(err, WebhookServiceError::WebhookNotFound));

    let active_webhook = Webhook {
        id: WebhookId::from(Uuid::from_u128(62)),
        tenant_id: tenant_id(),
        user_id: service_account_id(),
        plugin_instance_id: instance_id(),
        function: "create".into(),
        name: "Active".into(),
        token_prefix: "cwh_expired_".into(),
        token_hash: vec![2],
        expires_at: None,
        last_used_at: None,
        created_at: Utc::now(),
        created_by: None,
    };

    let mut webhooks = MockWebhookRepository::new();

    webhooks
        .expect_find_by_hash()
        .times(1)
        .returning(move |_| Ok(Some(active_webhook.clone())));

    let mut accounts = MockWebhookAccountVerifier::new();

    accounts.expect_verify().times(1).returning(|_, _| Ok(None));

    let mut tokens = MockTokenFactory::new();

    tokens.expect_matches().returning(|_, _| true);
    tokens.expect_hash().returning(|_| vec![2]);

    let service = build_service(
        webhooks,
        MockUserRepository::new(),
        MockWebhookAuthorizer::new(),
        MockWebhookPluginInvoker::new(),
        accounts,
        tokens,
        None,
    );

    let err = service
        .invoke(
            &WebhookToken::new(raw_token),
            json!({}),
            IdempotencyKey::try_from("wh-key").unwrap(),
        )
        .await
        .unwrap_err();

    assert!(matches!(err, WebhookServiceError::WebhookNotFound));

    let lost_access_webhook = Webhook {
        id: WebhookId::from(Uuid::from_u128(63)),
        tenant_id: tenant_id(),
        user_id: service_account_id(),
        plugin_instance_id: instance_id(),
        function: "create".into(),
        name: "Lost Access".into(),
        token_prefix: "cwh_expired_".into(),
        token_hash: vec![3],
        expires_at: None,
        last_used_at: None,
        created_at: Utc::now(),
        created_by: None,
    };

    let mut webhooks = MockWebhookRepository::new();

    webhooks
        .expect_find_by_hash()
        .times(1)
        .returning(move |_| Ok(Some(lost_access_webhook.clone())));

    let mut accounts = MockWebhookAccountVerifier::new();

    accounts
        .expect_verify()
        .times(1)
        .returning(|_, _| Ok(Some(sample_active_account())));

    let mut plugins = MockWebhookPluginInvoker::new();

    plugins
        .expect_execute_rpc()
        .times(1)
        .returning(|_, _, _, _| Err(PluginServiceError::PluginInstanceNotFound));

    let mut tokens = MockTokenFactory::new();

    tokens.expect_matches().returning(|_, _| true);
    tokens.expect_hash().returning(|_| vec![3]);

    let service = build_service(
        webhooks,
        MockUserRepository::new(),
        MockWebhookAuthorizer::new(),
        plugins,
        accounts,
        tokens,
        None,
    );

    let err = service
        .invoke(
            &WebhookToken::new(raw_token),
            json!({}),
            IdempotencyKey::try_from("wh-key").unwrap(),
        )
        .await
        .unwrap_err();

    assert!(matches!(err, WebhookServiceError::WebhookNotFound));
}

#[tokio::test]
async fn invoke_throttles_last_used_updates_within_one_minute() {
    let raw_token = "cwh_throttled_last_used_token";
    let recent_webhook = Webhook {
        id: WebhookId::from(Uuid::from_u128(64)),
        tenant_id: tenant_id(),
        user_id: service_account_id(),
        plugin_instance_id: instance_id(),
        function: "create".into(),
        name: "Recent".into(),
        token_prefix: "cwh_throttle".into(),
        token_hash: vec![4],
        expires_at: None,
        last_used_at: Some(Utc::now() - Duration::seconds(30)),
        created_at: Utc::now(),
        created_by: None,
    };

    let mut webhooks = MockWebhookRepository::new();

    webhooks
        .expect_find_by_hash()
        .times(1)
        .returning(move |_| Ok(Some(recent_webhook.clone())));

    webhooks.expect_touch_last_used().times(0);

    let mut accounts = MockWebhookAccountVerifier::new();

    accounts
        .expect_verify()
        .times(1)
        .returning(|_, _| Ok(Some(sample_active_account())));

    let mut plugins = MockWebhookPluginInvoker::new();

    plugins
        .expect_execute_rpc()
        .times(1)
        .returning(|_, _, _, _| Ok(json!({ "ok": true })));

    let mut tokens = MockTokenFactory::new();

    tokens.expect_matches().returning(|_, _| true);
    tokens.expect_hash().returning(|_| vec![4]);

    let service = build_service(
        webhooks,
        MockUserRepository::new(),
        MockWebhookAuthorizer::new(),
        plugins,
        accounts,
        tokens,
        None,
    );

    assert_eq!(
        service
            .invoke(
                &WebhookToken::new(raw_token),
                json!({}),
                IdempotencyKey::try_from("wh-key").unwrap(),
            )
            .await
            .unwrap(),
        json!({ "ok": true })
    );

    let stale_webhook = Webhook {
        id: WebhookId::from(Uuid::from_u128(65)),
        tenant_id: tenant_id(),
        user_id: service_account_id(),
        plugin_instance_id: instance_id(),
        function: "create".into(),
        name: "Stale".into(),
        token_prefix: "cwh_throttle".into(),
        token_hash: vec![5],
        expires_at: None,
        last_used_at: Some(Utc::now() - Duration::seconds(61)),
        created_at: Utc::now(),
        created_by: None,
    };

    let mut webhooks = MockWebhookRepository::new();

    webhooks
        .expect_find_by_hash()
        .times(1)
        .returning(move |_| Ok(Some(stale_webhook.clone())));

    webhooks
        .expect_touch_last_used()
        .times(1)
        .returning(|_, _, _| Ok(()));

    let mut accounts = MockWebhookAccountVerifier::new();

    accounts
        .expect_verify()
        .times(1)
        .returning(|_, _| Ok(Some(sample_active_account())));

    let mut plugins = MockWebhookPluginInvoker::new();

    plugins
        .expect_execute_rpc()
        .times(1)
        .returning(|_, _, _, _| Ok(json!({ "ok": true })));

    let mut tokens = MockTokenFactory::new();

    tokens.expect_matches().returning(|_, _| true);
    tokens.expect_hash().returning(|_| vec![5]);

    let service = build_service(
        webhooks,
        MockUserRepository::new(),
        MockWebhookAuthorizer::new(),
        plugins,
        accounts,
        tokens,
        None,
    );

    assert_eq!(
        service
            .invoke(
                &WebhookToken::new(raw_token),
                json!({}),
                IdempotencyKey::try_from("wh-key").unwrap(),
            )
            .await
            .unwrap(),
        json!({ "ok": true })
    );
}

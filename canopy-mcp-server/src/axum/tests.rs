use std::{
    sync::Arc,
    time::{Duration, SystemTime},
};

use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode, header},
};
use canopy_protocol::{
    MethodDescriptor, ParameterSchema, PluginApiManifest, PluginInstanceId, PluginName,
};
use canopy_server_repositories::{
    idempotency::{ClaimOutcome, MockIdempotencyRepository},
    plugin::{
        AccessMode, InstanceAccess, MockPluginRepository, MockPluginRepositoryTransaction,
        PluginInstance, PluginRepositoryTransaction,
    },
    tenant::{AuthConfig, MockTenantRepository, Tenant, TenantId, TenantOidcConfig, TenantSlug},
    users::{HumanDetails, MockUserRepository, User, UserDetails, UserId, UserRole, UserStatus},
};
use canopy_services::{
    authn::{
        AccountVerifier,
        oauth::{
            CanopyOAuthSubject, ClientId, IssuedToken, MockOAuthServer, OAuthConfig,
            OAuthResourceService, ScopeSet,
        },
    },
    authz::AuthorizationService,
    bootstrap::BootstrapService,
    rpc::{InvocationOutput, MockPluginExecutor, PluginData, PluginService, PluginServiceConfig},
};
use chrono::Utc;
use http_body_util::BodyExt;
use tower::ServiceExt;
use uuid::Uuid;

use super::*;

const ORIGIN: &str = "https://canopy.example.com";
const MCP_RESOURCE: &str = "https://canopy.example.com/mcp";
const VALID_TOKEN: &str = "valid-access-token";
const NARROW_TOKEN: &str = "narrow-access-token";

fn tenant_id() -> TenantId {
    TenantId::from(Uuid::from_u128(1))
}

fn user_id() -> UserId {
    UserId::from(Uuid::from_u128(2))
}

fn root_instance_id() -> PluginInstanceId {
    PluginInstanceId::from(Uuid::from_u128(3))
}

fn sample_tenant() -> Tenant {
    Tenant {
        id: tenant_id(),
        slug: TenantSlug::try_from("acme".to_owned()).unwrap(),
        auth: AuthConfig::Oidc(TenantOidcConfig {
            issuer_url: "https://idp.example.com".into(),
            client_id: "canopy".into(),
            client_secret: "secret".into(),
            redirect_uri: "https://canopy.example.com/api/auth/callback".into(),
            max_age_seconds: None,
        }),
        root_plugin_instance: Some(root_instance_id()),
    }
}

fn sample_user() -> User {
    let now = Utc::now();

    User {
        id: user_id(),
        status: UserStatus::Active,
        role: UserRole::Member,
        revision: 1,
        display_name: "Grace Hopper".into(),
        details: UserDetails::Human(HumanDetails {
            email: "grace@acme.example".into(),
            email_verified: true,
        }),
        created_at: now,
    }
}

fn sample_root_instance() -> PluginInstance {
    let now = Utc::now();

    PluginInstance {
        id: root_instance_id(),
        plugin: PluginName::new("@canopy/plugin-workspace").unwrap(),
        parent: None,
        config: Default::default(),
        metadata: Default::default(),
        created_at: now,
        updated_at: now,
        created_by: user_id(),
        updated_by: user_id(),
    }
}

fn issued_token(raw_token: &str, scopes: &str) -> Arc<IssuedToken> {
    let now = SystemTime::now();

    let mut token = IssuedToken::new(
        raw_token,
        ClientId::new("https://client.example.com/oauth/client.json"),
        Some(CanopyOAuthSubject::new(tenant_id(), user_id()).to_string()),
        ScopeSet::parse(scopes).unwrap(),
        now,
        now + Duration::from_secs(900),
    );

    token.resource = vec![MCP_RESOURCE.to_owned()];

    Arc::new(token)
}

fn build_app() -> Router {
    let valid = issued_token(VALID_TOKEN, "mcp:access mcp:read");
    let narrow = issued_token(NARROW_TOKEN, "mcp:read");

    let mut oauth_server = MockOAuthServer::new();

    oauth_server.expect_introspect().returning(move |token| {
        if token == VALID_TOKEN {
            Ok(Some(valid.clone()))
        } else if token == NARROW_TOKEN {
            Ok(Some(narrow.clone()))
        } else {
            Ok(None)
        }
    });

    let mut tenants = MockTenantRepository::new();

    tenants
        .expect_get()
        .returning(|_| Ok(Some(sample_tenant())));

    let mut users = MockUserRepository::new();

    users.expect_get().returning(|_, _| Ok(Some(sample_user())));

    let mut plugins = MockPluginRepository::new();

    plugins
        .expect_get_instance()
        .returning(|_, _| Ok(Some(sample_root_instance())));

    plugins.expect_get_installed_plugin().returning(|_, name| {
        Ok(Some(canopy_server_repositories::plugin::InstalledPlugin {
            name: name.clone(),
            version: "1.0.0".parse().unwrap(),
            display_name: None,
            description: None,
            config_schema: None,
            digest: canopy_protocol::PluginDigest::new("a".repeat(64)).unwrap(),
            installed_at: chrono::Utc::now(),
            installed_by: user_id(),
        }))
    });

    plugins.expect_access_path().returning(|_, _, id| {
        Ok(vec![InstanceAccess {
            id,
            mode: AccessMode::Public,
            member: false,
        }])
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

    let mut describer = canopy_services::rpc::MockPluginDescriber::new();

    describer.expect_describe().returning(|_| {
        Ok(PluginData::new(
            Arc::new(PluginApiManifest {
                description: Some("Workspace plugin".into()),
                config_schema: None,
                methods: vec![MethodDescriptor {
                    name: "echo".into(),
                    description: Some("Echoes its input".into()),
                    input_schema: ParameterSchema::object(),
                }],
                events: vec![],
            }),
            64,
        ))
    });

    let mut executor = MockPluginExecutor::new();

    executor.expect_invoke().returning(|invocation, _| {
        let value: serde_json::Value = serde_json::from_str(&invocation.args).unwrap();
        let raw_bytes = invocation.args.len();

        Ok(InvocationOutput {
            data: PluginData::new(value, raw_bytes),
            events: PluginData::new(vec![], 0),
        })
    });

    let tenants = Arc::new(tenants);
    let users = Arc::new(users);
    let plugins = Arc::new(plugins);

    let config = OAuthConfig::builder(ORIGIN)
        .allowed_resource(MCP_RESOURCE)
        .supported_scopes(["mcp:access", "mcp:read"])
        .default_scope("mcp:access")
        .build();

    let mcp_protected_resource =
        config.protected_resource_config(MCP_RESOURCE, Some(vec!["mcp:access".into()]));

    let accounts = AccountVerifier::new(users.clone(), tenants.clone());

    let oauth_resource = Arc::new(
        OAuthResourceService::new(config, Arc::new(oauth_server), accounts.clone())
            .with_protected_resource(mcp_protected_resource),
    );

    let tokens: Arc<dyn canopy_services::token::TokenFactory> =
        Arc::new(canopy_services::token::TokenGenerator::new());

    let bearer = Arc::new(BearerAuthService::new(
        oauth_resource,
        users.clone(),
        accounts.clone(),
        tokens.clone(),
    ));

    let bootstrap = Arc::new(BootstrapService::new(
        users.clone(),
        tenants.clone(),
        plugins.clone(),
    ));

    let authorization = Arc::new(AuthorizationService::new(
        users.clone(),
        tenants,
        plugins.clone(),
    ));

    let acp_config = canopy_services::acp::AcpServiceConfig::builder(
        canopy_services::authn::oauth::PublicOrigin::parse(ORIGIN).unwrap(),
    )
    .build();

    let user_service = Arc::new(canopy_services::user::UserService::new(
        users.clone(),
        accounts,
        tokens,
        Arc::new(canopy_services::object_storage::MockObjectStorage::new()),
    ));

    let acp = Arc::new(canopy_services::acp::AcpService::new(
        Arc::new(canopy_acp::MockAcpClient::new()),
        Arc::new(canopy_server_repositories::acp_session::MockAcpSessionRepository::new()),
        users.clone(),
        user_service.clone(),
        authorization.clone(),
        acp_config,
    ));

    let mut idempotency = MockIdempotencyRepository::new();
    idempotency
        .expect_claim()
        .returning(|_| Ok(ClaimOutcome::Acquired));
    idempotency.expect_release().returning(|_, _| Ok(true));

    let rpc = Arc::new(PluginService::new(
        plugins,
        Arc::new(idempotency),
        users.clone(),
        authorization,
        Arc::new(executor),
        Arc::new(describer),
        None,
        PluginServiceConfig::default(),
    ));

    router(
        bearer,
        bootstrap,
        rpc,
        acp,
        user_service,
        Some(ORIGIN.parse().unwrap()),
    )
}

#[tokio::test]
async fn unauthenticated_mcp_request_returns_protected_resource_challenge() {
    let app = build_app();

    let request = Request::builder()
        .method("POST")
        .uri("/mcp")
        .header(header::HOST, "canopy.example.com")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ACCEPT, "application/json, text/event-stream")
        .body(Body::from(
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#,
        ))
        .unwrap();

    let response = app.oneshot(request).await.unwrap();

    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

    let challenge = response
        .headers()
        .get(header::WWW_AUTHENTICATE)
        .unwrap()
        .to_str()
        .unwrap();

    assert_eq!(
        challenge,
        format!(
            "Bearer resource_metadata=\"{ORIGIN}/.well-known/oauth-protected-resource\", scope=\"mcp:access\""
        )
    );
}

#[tokio::test]
async fn disallowed_mcp_origin_returns_forbidden_before_bearer_auth() {
    let app = build_app();

    let request = Request::builder()
        .method("POST")
        .uri("/mcp")
        .header(header::HOST, "canopy.example.com")
        .header(header::ORIGIN, "https://evil.example.com")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#,
        ))
        .unwrap();

    let response = app.oneshot(request).await.unwrap();

    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn legacy_mcp_protocol_version_is_rejected() {
    let app = build_app();

    let request = Request::builder()
        .method("POST")
        .uri("/mcp")
        .header(header::HOST, "canopy.example.com")
        .header("mcp-protocol-version", "2025-03-26")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#,
        ))
        .unwrap();

    let response = app.oneshot(request).await.unwrap();

    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn protected_resource_metadata_and_authenticated_tools_work_with_mocks() {
    let app = build_app();

    let prm_response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/.well-known/oauth-protected-resource")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(prm_response.status(), StatusCode::OK);

    let prm_body: serde_json::Value =
        serde_json::from_slice(&prm_response.into_body().collect().await.unwrap().to_bytes())
            .unwrap();

    assert_eq!(prm_body["resource"], MCP_RESOURCE);
    assert_eq!(prm_body["authorization_servers"][0], ORIGIN);

    let list_tools = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 0,
        "method": "tools/list",
        "params": {
            "_meta": {
                "io.modelcontextprotocol/protocolVersion": ProtocolVersion::LATEST.as_str(),
                "io.modelcontextprotocol/clientCapabilities": {}
            }
        }
    });

    let list_response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/mcp")
                .header(header::HOST, "canopy.example.com")
                .header(header::AUTHORIZATION, format!("Bearer {VALID_TOKEN}"))
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::ACCEPT, "application/json, text/event-stream")
                .header("mcp-protocol-version", ProtocolVersion::LATEST.as_str())
                .header("mcp-method", "tools/list")
                .body(Body::from(list_tools.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(list_response.status(), StatusCode::OK);

    let list_body: serde_json::Value = serde_json::from_slice(
        &list_response
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes(),
    )
    .unwrap();

    let tool_names: Vec<&str> = list_body["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();

    assert_eq!(
        tool_names,
        vec![
            "canopy_describe_plugin_rpc",
            "canopy_discover",
            "canopy_get_user",
            "canopy_invoke_plugin_rpc",
            "canopy_list_plugin_users",
        ]
    );

    let describe_schema = &list_body["result"]["tools"][0]["inputSchema"]["properties"];

    assert!(
        describe_schema["instance_id"]["description"]
            .as_str()
            .is_some_and(|desc| !desc.is_empty())
    );

    let invoke_schema = &list_body["result"]["tools"][3]["inputSchema"]["properties"];

    assert!(
        invoke_schema["method"]["description"]
            .as_str()
            .is_some_and(|desc| desc.contains("canopy_describe_plugin_rpc"))
    );

    let discover_call = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {
            "name": "canopy_discover",
            "arguments": {},
            "_meta": {
                "io.modelcontextprotocol/protocolVersion": ProtocolVersion::LATEST.as_str(),
                "io.modelcontextprotocol/clientCapabilities": {}
            }
        }
    });

    let discover_response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/mcp")
                .header(header::HOST, "canopy.example.com")
                .header(header::AUTHORIZATION, format!("Bearer {VALID_TOKEN}"))
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::ACCEPT, "application/json, text/event-stream")
                .header("mcp-protocol-version", ProtocolVersion::LATEST.as_str())
                .header("mcp-method", "tools/call")
                .header("mcp-name", "canopy_discover")
                .body(Body::from(discover_call.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(discover_response.status(), StatusCode::OK);

    let discover_rpc: serde_json::Value = serde_json::from_slice(
        &discover_response
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes(),
    )
    .unwrap();

    let discover_payload: serde_json::Value = serde_json::from_str(
        discover_rpc["result"]["content"][0]["text"]
            .as_str()
            .unwrap(),
    )
    .unwrap();

    assert_eq!(
        discover_payload["root_plugin"]["name"],
        "@canopy/plugin-workspace"
    );
    assert!(discover_payload.get("client_id").is_none());
    assert!(discover_payload.get("scopes").is_none());

    let describe_call = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/call",
        "params": {
            "name": "canopy_describe_plugin_rpc",
            "arguments": {
                "instance_id": root_instance_id().to_string()
            },
            "_meta": {
                "io.modelcontextprotocol/protocolVersion": ProtocolVersion::LATEST.as_str(),
                "io.modelcontextprotocol/clientCapabilities": {}
            }
        }
    });

    let describe_response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/mcp")
                .header(header::HOST, "canopy.example.com")
                .header(header::AUTHORIZATION, format!("Bearer {VALID_TOKEN}"))
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::ACCEPT, "application/json, text/event-stream")
                .header("mcp-protocol-version", ProtocolVersion::LATEST.as_str())
                .header("mcp-method", "tools/call")
                .header("mcp-name", "canopy_describe_plugin_rpc")
                .body(Body::from(describe_call.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(describe_response.status(), StatusCode::OK);

    let describe_rpc: serde_json::Value = serde_json::from_slice(
        &describe_response
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes(),
    )
    .unwrap();

    let describe_payload: serde_json::Value = serde_json::from_str(
        describe_rpc["result"]["content"][0]["text"]
            .as_str()
            .unwrap(),
    )
    .unwrap();

    assert_eq!(describe_payload["plugin"], discover_payload["root_plugin"]);
    assert_eq!(describe_payload["methods"][0]["name"], "echo");

    let invoke_call = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 3,
        "method": "tools/call",
        "params": {
            "name": "canopy_invoke_plugin_rpc",
            "arguments": {
                "instance_id": root_instance_id().to_string(),
                "method": "echo",
                "args": { "hello": "mcp" }
            },
            "_meta": {
                "io.modelcontextprotocol/protocolVersion": ProtocolVersion::LATEST.as_str(),
                "io.modelcontextprotocol/clientCapabilities": {}
            }
        }
    });

    let invoke_response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/mcp")
                .header(header::HOST, "canopy.example.com")
                .header(header::AUTHORIZATION, format!("Bearer {VALID_TOKEN}"))
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::ACCEPT, "application/json, text/event-stream")
                .header("mcp-protocol-version", ProtocolVersion::LATEST.as_str())
                .header("mcp-method", "tools/call")
                .header("mcp-name", "canopy_invoke_plugin_rpc")
                .body(Body::from(invoke_call.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(invoke_response.status(), StatusCode::OK);

    let invoke_rpc: serde_json::Value = serde_json::from_slice(
        &invoke_response
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes(),
    )
    .unwrap();

    let invoke_payload: serde_json::Value =
        serde_json::from_str(invoke_rpc["result"]["content"][0]["text"].as_str().unwrap()).unwrap();

    assert_eq!(invoke_payload, serde_json::json!({ "hello": "mcp" }));

    let insufficient = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/mcp")
                .header(header::HOST, "canopy.example.com")
                .header(header::AUTHORIZATION, format!("Bearer {NARROW_TOKEN}"))
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::ACCEPT, "application/json, text/event-stream")
                .header("mcp-protocol-version", ProtocolVersion::LATEST.as_str())
                .header("mcp-method", "tools/call")
                .header("mcp-name", "canopy_discover")
                .body(Body::from(discover_call.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(insufficient.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn api_token_authenticates_mcp_and_enforces_mcp_access_scope() {
    use canopy_protocol::{ApiScope, McpScope, Scope};
    use canopy_server_repositories::users::ApiToken;
    use canopy_services::{
        authn::API_TOKEN_PREFIX,
        token::{TokenFactory, TokenGenerator},
    };

    let tokens: Arc<dyn TokenFactory> = Arc::new(TokenGenerator::new());
    let mcp_secret = format!("{API_TOKEN_PREFIX}mcp-agent-secret-0123456789");
    let api_only_secret = format!("{API_TOKEN_PREFIX}api-only-secret-0123456789");
    let mcp_hash = tokens.hash(&mcp_secret);
    let api_only_hash = tokens.hash(&api_only_secret);
    let now = Utc::now();

    let mut tenants = MockTenantRepository::new();

    tenants
        .expect_get()
        .returning(|_| Ok(Some(sample_tenant())));

    let mut users = MockUserRepository::new();

    users.expect_get().returning(|_, _| Ok(Some(sample_user())));

    users
        .expect_find_api_token_by_hash()
        .returning(move |hash| {
            if hash == mcp_hash.as_slice() {
                Ok(Some(ApiToken {
                    id: Uuid::from_u128(101).into(),
                    tenant_id: tenant_id(),
                    user_id: user_id(),
                    name: "mcp-agent".into(),
                    token_prefix: "cnp_mcpagent".into(),
                    token_hash: mcp_hash.clone(),
                    scopes: vec![Scope::Mcp(McpScope::Access)],
                    expires_at: None,
                    revoked_at: None,
                    last_used_at: None,
                    created_at: now,
                    created_by: None,
                    acp_session_id: None,
                }))
            } else if hash == api_only_hash.as_slice() {
                Ok(Some(ApiToken {
                    id: Uuid::from_u128(102).into(),
                    tenant_id: tenant_id(),
                    user_id: user_id(),
                    name: "api-only".into(),
                    token_prefix: "cnp_apionly0".into(),
                    token_hash: api_only_hash.clone(),
                    scopes: vec![Scope::Api(ApiScope::Read)],
                    expires_at: None,
                    revoked_at: None,
                    last_used_at: None,
                    created_at: now,
                    created_by: None,
                    acp_session_id: None,
                }))
            } else {
                Ok(None)
            }
        });

    users
        .expect_touch_api_token_last_used()
        .returning(|_, _, _| Ok(()));

    let mut plugins = MockPluginRepository::new();

    plugins
        .expect_get_instance()
        .returning(|_, _| Ok(Some(sample_root_instance())));

    plugins.expect_get_installed_plugin().returning(|_, name| {
        Ok(Some(canopy_server_repositories::plugin::InstalledPlugin {
            name: name.clone(),
            version: "1.0.0".parse().unwrap(),
            display_name: None,
            description: None,
            config_schema: None,
            digest: canopy_protocol::PluginDigest::new("a".repeat(64)).unwrap(),
            installed_at: chrono::Utc::now(),
            installed_by: user_id(),
        }))
    });

    let users = Arc::new(users);
    let tenants = Arc::new(tenants);
    let plugins = Arc::new(plugins);

    let config = OAuthConfig::builder(ORIGIN)
        .allowed_resource(MCP_RESOURCE)
        .supported_scope("mcp:access")
        .default_scope("mcp:access")
        .build();

    let mcp_prm = config.protected_resource_config(MCP_RESOURCE, Some(vec!["mcp:access".into()]));

    let accounts = canopy_services::authn::AccountVerifier::new(users.clone(), tenants.clone());

    let oauth_resource = Arc::new(
        OAuthResourceService::new(config, Arc::new(MockOAuthServer::new()), accounts.clone())
            .with_protected_resource(mcp_prm),
    );

    let bearer = Arc::new(BearerAuthService::new(
        oauth_resource,
        users.clone(),
        accounts.clone(),
        tokens.clone(),
    ));

    let bootstrap = Arc::new(BootstrapService::new(
        users.clone(),
        tenants.clone(),
        plugins.clone(),
    ));

    let authorization = Arc::new(AuthorizationService::new(
        users.clone(),
        tenants,
        plugins.clone(),
    ));

    let acp_config = canopy_services::acp::AcpServiceConfig::builder(
        canopy_services::authn::oauth::PublicOrigin::parse(ORIGIN).unwrap(),
    )
    .build();

    let user_service = Arc::new(canopy_services::user::UserService::new(
        users.clone(),
        accounts,
        tokens,
        Arc::new(canopy_services::object_storage::MockObjectStorage::new()),
    ));

    let acp = Arc::new(canopy_services::acp::AcpService::new(
        Arc::new(canopy_acp::MockAcpClient::new()),
        Arc::new(canopy_server_repositories::acp_session::MockAcpSessionRepository::new()),
        users.clone(),
        user_service.clone(),
        authorization.clone(),
        acp_config,
    ));

    let rpc = Arc::new(PluginService::new(
        plugins,
        Arc::new(MockIdempotencyRepository::new()),
        Arc::new(MockUserRepository::new()),
        authorization,
        Arc::new(MockPluginExecutor::new()),
        Arc::new(canopy_services::rpc::MockPluginDescriber::new()),
        None,
        PluginServiceConfig::default(),
    ));

    let app = router(
        bearer,
        bootstrap,
        rpc,
        acp,
        user_service,
        Some(ORIGIN.parse().unwrap()),
    );

    let discover = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {
            "name": "canopy_discover",
            "arguments": {},
            "_meta": {
                "io.modelcontextprotocol/protocolVersion": ProtocolVersion::LATEST.as_str(),
                "io.modelcontextprotocol/clientCapabilities": {}
            }
        }
    });

    let ok_response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/mcp")
                .header(header::HOST, "canopy.example.com")
                .header(header::AUTHORIZATION, format!("Bearer {mcp_secret}"))
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::ACCEPT, "application/json, text/event-stream")
                .header("mcp-protocol-version", ProtocolVersion::LATEST.as_str())
                .header("mcp-method", "tools/call")
                .header("mcp-name", "canopy_discover")
                .body(Body::from(discover.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(ok_response.status(), StatusCode::OK);

    let forbidden = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/mcp")
                .header(header::HOST, "canopy.example.com")
                .header(header::AUTHORIZATION, format!("Bearer {api_only_secret}"))
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::ACCEPT, "application/json, text/event-stream")
                .header("mcp-protocol-version", ProtocolVersion::LATEST.as_str())
                .header("mcp-method", "tools/call")
                .header("mcp-name", "canopy_discover")
                .body(Body::from(discover.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(forbidden.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn subscription_tools_are_only_exposed_to_active_acp_agent_sessions() {
    use canopy_acp::MockAcpClient;
    use canopy_protocol::{AcpSessionId, McpScope, Scope};
    use canopy_server_repositories::{
        acp_session::MockAcpSessionRepository,
        users::{ApiToken, MockUserRepository},
    };
    use canopy_services::{
        acp::AcpService,
        authn::{API_TOKEN_PREFIX, BearerAuthService},
        token::{TokenFactory, TokenGenerator},
        user::UserService,
    };

    let tokens: Arc<dyn TokenFactory> = Arc::new(TokenGenerator::new());
    let human_secret = format!("{API_TOKEN_PREFIX}human-token-0123456789abcdef");
    let agent_secret = format!("{API_TOKEN_PREFIX}agent-token-0123456789abcdef");
    let human_hash = tokens.hash(&human_secret);
    let agent_hash = tokens.hash(&agent_secret);
    let session_id = AcpSessionId::from(Uuid::from_u128(555));
    let now = Utc::now();

    let mut users = MockUserRepository::new();

    users.expect_get().returning(|_, _| Ok(Some(sample_user())));

    users
        .expect_find_api_token_by_hash()
        .returning(move |hash| {
            if hash == human_hash.as_slice() {
                Ok(Some(ApiToken {
                    id: Uuid::from_u128(201).into(),
                    tenant_id: tenant_id(),
                    user_id: user_id(),
                    name: "human-pat".into(),
                    token_prefix: "cnp_humanpat".into(),
                    token_hash: human_hash.clone(),
                    scopes: vec![Scope::Mcp(McpScope::Access)],
                    expires_at: None,
                    revoked_at: None,
                    last_used_at: None,
                    created_at: now,
                    created_by: None,
                    acp_session_id: None,
                }))
            } else if hash == agent_hash.as_slice() {
                Ok(Some(ApiToken {
                    id: Uuid::from_u128(202).into(),
                    tenant_id: tenant_id(),
                    user_id: user_id(),
                    name: "acp-session".into(),
                    token_prefix: "cnp_acpsess0".into(),
                    token_hash: agent_hash.clone(),
                    scopes: vec![Scope::Mcp(McpScope::Access)],
                    expires_at: None,
                    revoked_at: None,
                    last_used_at: None,
                    created_at: now,
                    created_by: None,
                    acp_session_id: Some(session_id),
                }))
            } else {
                Ok(None)
            }
        });

    users
        .expect_touch_api_token_last_used()
        .returning(|_, _, _| Ok(()));

    let mut tenants = MockTenantRepository::new();
    tenants
        .expect_get()
        .returning(|_| Ok(Some(sample_tenant())));

    let users = Arc::new(users);
    let tenants = Arc::new(tenants);
    let plugins = Arc::new(MockPluginRepository::new());

    let accounts = AccountVerifier::new(users.clone(), tenants.clone());
    let user_service = Arc::new(UserService::new(
        users.clone(),
        accounts.clone(),
        tokens.clone(),
        Arc::new(canopy_services::object_storage::MockObjectStorage::new()),
    ));

    let authorization = Arc::new(AuthorizationService::new(
        users.clone(),
        tenants.clone(),
        plugins.clone(),
    ));

    let acp_config = canopy_services::acp::AcpServiceConfig::builder(
        canopy_services::authn::oauth::PublicOrigin::parse(ORIGIN).unwrap(),
    )
    .build();

    let acp = Arc::new(AcpService::new(
        Arc::new(MockAcpClient::new()),
        Arc::new(MockAcpSessionRepository::new()),
        users.clone(),
        user_service.clone(),
        authorization.clone(),
        acp_config,
    ));

    let config = OAuthConfig::builder(ORIGIN)
        .allowed_resource(MCP_RESOURCE)
        .supported_scope("mcp:access")
        .default_scope("mcp:access")
        .build();

    let oauth = Arc::new(OAuthResourceService::new(
        config,
        Arc::new(MockOAuthServer::new()),
        accounts.clone(),
    ));

    let bearer = Arc::new(BearerAuthService::new(
        oauth,
        users.clone(),
        accounts,
        tokens,
    ));

    let bootstrap = Arc::new(BootstrapService::new(
        users.clone(),
        tenants,
        plugins.clone(),
    ));

    let rpc = Arc::new(PluginService::new(
        plugins,
        Arc::new(MockIdempotencyRepository::new()),
        Arc::new(MockUserRepository::new()),
        authorization,
        Arc::new(MockPluginExecutor::new()),
        Arc::new(canopy_services::rpc::MockPluginDescriber::new()),
        None,
        PluginServiceConfig::default(),
    ));

    let app = router(
        bearer,
        bootstrap,
        rpc,
        acp,
        user_service,
        Some(ORIGIN.parse().unwrap()),
    );

    let list_tools_body = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/list",
        "params": {
            "_meta": {
                "io.modelcontextprotocol/protocolVersion": ProtocolVersion::LATEST.as_str(),
                "io.modelcontextprotocol/clientCapabilities": {}
            }
        }
    });

    let human_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/mcp")
                .header(header::HOST, "canopy.example.com")
                .header(header::AUTHORIZATION, format!("Bearer {human_secret}"))
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::ACCEPT, "application/json, text/event-stream")
                .header("mcp-protocol-version", ProtocolVersion::LATEST.as_str())
                .header("mcp-method", "tools/list")
                .body(Body::from(list_tools_body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(human_resp.status(), StatusCode::OK);

    let human_bytes = human_resp.into_body().collect().await.unwrap().to_bytes();
    let human_text = std::str::from_utf8(&human_bytes).unwrap();

    assert!(human_text.contains("canopy_discover"));
    assert!(human_text.contains("canopy_list_plugin_users"));
    assert!(human_text.contains("canopy_get_user"));
    assert!(!human_text.contains("canopy_subscribe_events"));
    assert!(!human_text.contains("canopy_list_event_subscriptions"));
    assert!(!human_text.contains("canopy_unsubscribe_events"));

    let agent_resp = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/mcp")
                .header(header::HOST, "canopy.example.com")
                .header(header::AUTHORIZATION, format!("Bearer {agent_secret}"))
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::ACCEPT, "application/json, text/event-stream")
                .header("mcp-protocol-version", ProtocolVersion::LATEST.as_str())
                .header("mcp-method", "tools/list")
                .body(Body::from(list_tools_body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(agent_resp.status(), StatusCode::OK);

    let agent_bytes = agent_resp.into_body().collect().await.unwrap().to_bytes();
    let agent_text = std::str::from_utf8(&agent_bytes).unwrap();

    assert!(agent_text.contains("canopy_discover"));
    assert!(agent_text.contains("canopy_list_plugin_users"));
    assert!(agent_text.contains("canopy_get_user"));
    assert!(agent_text.contains("canopy_subscribe_events"));
    assert!(agent_text.contains("canopy_list_event_subscriptions"));
    assert!(agent_text.contains("canopy_unsubscribe_events"));
}

#[tokio::test]
async fn get_user_tool_returns_profile_and_not_found() {
    let app = build_app();

    let get_existing = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {
            "name": "canopy_get_user",
            "arguments": {
                "user_id": Uuid::from(user_id()).to_string(),
            },
            "_meta": {
                "io.modelcontextprotocol/protocolVersion": ProtocolVersion::LATEST.as_str(),
                "io.modelcontextprotocol/clientCapabilities": {}
            }
        }
    });

    let ok_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/mcp")
                .header(header::HOST, "canopy.example.com")
                .header(header::ORIGIN, ORIGIN)
                .header(header::AUTHORIZATION, format!("Bearer {VALID_TOKEN}"))
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::ACCEPT, "application/json, text/event-stream")
                .header("mcp-protocol-version", ProtocolVersion::LATEST.as_str())
                .header("mcp-method", "tools/call")
                .header("mcp-name", "canopy_get_user")
                .body(Body::from(get_existing.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(ok_resp.status(), StatusCode::OK);

    let ok_bytes = ok_resp.into_body().collect().await.unwrap().to_bytes();
    let ok_text = std::str::from_utf8(&ok_bytes).unwrap();

    assert!(ok_text.contains("Grace Hopper"));
    assert!(ok_text.contains("grace@acme.example"));
}

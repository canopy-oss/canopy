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
    MethodDescriptor, ParameterSchema, PluginApiManifest, PluginIdentity, PluginInstance,
    PluginInstanceId, PluginName, PluginVersion,
};
use canopy_server_event_bus::MockEventBus;
use canopy_server_repositories::{
    plugin::{
        AccessMode, InstanceAccess, MockPluginRepository, MockPluginRepositoryTransaction,
        PluginRepositoryTransaction,
    },
    tenant::{AuthConfig, MockTenantRepository, Tenant, TenantId, TenantOidcConfig, TenantSlug},
    users::{MockUserRepository, Profile, User, UserId, UserRole, UserStatus},
};
use canopy_services::{
    authz::AuthorizationService,
    bootstrap::BootstrapService,
    oauth::{
        CanopyOAuthSubject, ClientId, IssuedToken, MockOAuthServer, OAuthConfig,
        OAuthResourceService, ScopeSet,
    },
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
        profile: Profile {
            display_name: "Grace Hopper".into(),
            email: "grace@acme.example".into(),
            email_verified: true,
            avatar_url: None,
        },
        created_at: now,
        profile_synced_at: now,
    }
}

fn sample_root_instance() -> PluginInstance {
    let now = Utc::now();

    PluginInstance {
        id: root_instance_id(),
        identity: PluginIdentity::new(
            PluginName::new("canopy/workspace").unwrap(),
            PluginVersion::new("0.1.0").unwrap(),
        ),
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
        tx.expect_commit().returning(|| Ok(()));
        tx.expect_rollback().returning(|| Ok(()));

        Ok(Box::new(tx) as Box<dyn PluginRepositoryTransaction>)
    });

    let mut executor = MockPluginExecutor::new();

    executor.expect_describe().returning(|_| {
        Ok(PluginData::new(
            PluginApiManifest {
                description: Some("Workspace plugin".into()),
                methods: vec![MethodDescriptor {
                    name: "echo".into(),
                    description: Some("Echoes its input".into()),
                    input_schema: ParameterSchema::object(),
                }],
            },
            64,
        ))
    });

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

    let oauth_resource = Arc::new(
        OAuthResourceService::new(
            config,
            Arc::new(oauth_server),
            canopy_services::authn::AccountVerifier::new(users.clone(), tenants.clone()),
        )
        .with_protected_resource(mcp_protected_resource),
    );

    let bootstrap = Arc::new(BootstrapService::new(
        users.clone(),
        tenants.clone(),
        plugins.clone(),
    ));

    let authorization = Arc::new(AuthorizationService::new(users, tenants, plugins.clone()));

    let rpc = Arc::new(PluginService::new(
        plugins,
        authorization,
        Arc::new(MockEventBus::new()),
        Arc::new(executor),
        PluginServiceConfig::default(),
    ));

    router(
        oauth_resource,
        bootstrap,
        rpc,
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
            "canopy_invoke_plugin_rpc"
        ]
    );

    let describe_schema = &list_body["result"]["tools"][0]["inputSchema"]["properties"];

    assert!(
        describe_schema["instance_id"]["description"]
            .as_str()
            .is_some_and(|desc| !desc.is_empty())
    );

    let invoke_schema = &list_body["result"]["tools"][2]["inputSchema"]["properties"];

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

    assert_eq!(discover_payload["root_plugin"]["name"], "canopy/workspace");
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

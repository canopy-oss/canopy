use std::sync::Arc;

use axum::{
    Extension,
    body::Body,
    http::{Method, Request, StatusCode, header},
};
use canopy_acp::{AcpClientError, AgentStreamMessage, MockAcpClient, SessionUpdate};
use canopy_protocol::{AcpSessionId, PluginInstanceId, UserId};
use canopy_server_repositories::{
    acp_session::{AcpSession, AcpSessionState, MockAcpSessionRepository},
    plugin::{AccessMode, InstanceAccess, MockPluginRepository},
    tenant::MockTenantRepository,
    users::{
        AgentDetails, AgentTransportConfig, HumanDetails, MockUserRepository, User, UserDetails,
        UserRole, UserStatus,
    },
};
use canopy_services::{
    acp::{AcpService, AcpServiceConfig},
    authn::{AccountVerifier, oauth::PublicOrigin},
    authz::AuthorizationService,
    user::UserService,
};
use chrono::Utc;
use http_body_util::BodyExt;
use serde_json::json;
use tower::ServiceExt;
use uuid::Uuid;

use super::AgentResponse;
use crate::routes::extractors::session::tests as session;

fn admin_user(id: UserId) -> User {
    let now = Utc::now();

    User {
        id,
        display_name: "Admin".into(),
        status: UserStatus::Active,
        role: UserRole::Admin,
        revision: 1,
        details: UserDetails::Human(HumanDetails {
            email: "admin@example.com".into(),
            email_verified: true,
        }),
        created_at: now,
    }
}

fn agent_user(id: UserId, created_by: UserId) -> User {
    User {
        id,
        display_name: "Helper".into(),
        status: UserStatus::Active,
        role: UserRole::Member,
        revision: 1,
        details: UserDetails::Agent(AgentDetails {
            description: Some("Chat assistant".into()),
            system_prompt: Some("Be helpful.".into()),
            transport: AgentTransportConfig::AcpHttp {
                endpoint_url: "https://agent.example.com/acp".into(),
                bearer_token: Some("super-secret-token".into()),
                headers: vec![("X-Api-Key".into(), "secret-header-val".into())],
                mcp_token_ttl_seconds: Some(3600),
            },
            created_by: Some(created_by),
        }),
        created_at: Utc::now(),
    }
}

fn build_app(
    users: MockUserRepository,
    plugins: MockPluginRepository,
    acp_sessions: MockAcpSessionRepository,
    transport: MockAcpClient,
) -> axum::Router {
    let users = Arc::new(users);
    let tenants_repo = Arc::new(MockTenantRepository::new());
    let plugins = Arc::new(plugins);
    let accounts = AccountVerifier::new(users.clone(), tenants_repo.clone());
    let user_service = Arc::new(UserService::new(
        users.clone(),
        accounts,
        Arc::new(canopy_services::token::TokenGenerator),
        Arc::new(canopy_services::object_storage::MockObjectStorage::new()),
    ));

    let authz = Arc::new(AuthorizationService::new(
        users.clone(),
        tenants_repo,
        plugins,
    ));

    let acp_config =
        AcpServiceConfig::builder(PublicOrigin::parse("https://canopy.example.com").unwrap())
            .build();

    let acp = Arc::new(AcpService::new(
        Arc::new(transport),
        Arc::new(acp_sessions),
        users,
        user_service,
        authz,
        acp_config,
    ));

    let api = super::router().with_state(acp.clone());

    axum::Router::from(api)
        .merge(super::stream_router(acp))
        .layer(Extension(session::verifier()))
        .layer(Extension(session::scoped_tenant()))
}

#[tokio::test]
async fn agent_crud_redacts_secrets_and_rejects_conflicting_patch() {
    let admin_id = UserId::from(Uuid::from_u128(2));
    let agent_id = UserId::from(Uuid::from_u128(101));

    let mut users = MockUserRepository::new();

    users.expect_get().returning(move |_, id| {
        if id == admin_id {
            Ok(Some(admin_user(admin_id)))
        } else if id == agent_id {
            Ok(Some(agent_user(agent_id, admin_id)))
        } else {
            Ok(None)
        }
    });

    users
        .expect_create()
        .once()
        .returning(move |_, _| Ok(agent_user(agent_id, admin_id)));

    users
        .expect_delete()
        .once()
        .returning(move |_, _| Ok(Some(agent_user(agent_id, admin_id))));

    let router = build_app(
        users,
        MockPluginRepository::new(),
        MockAcpSessionRepository::new(),
        MockAcpClient::new(),
    );

    let create = Request::builder()
        .method(Method::POST)
        .uri("/api/agents")
        .header(header::COOKIE, session::cookie(Uuid::from_u128(2)))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({
                "display_name": "Helper",
                "description": "Chat assistant",
                "system_prompt": "Be helpful.",
                "role": "member",
                "transport": {
                    "type": "acp_http",
                    "endpoint_url": "https://agent.example.com/acp",
                    "bearer_token": "super-secret-token",
                    "headers": [{ "name": "X-Api-Key", "value": "secret-header-val" }],
                    "mcp_token_ttl_seconds": 3600
                }
            })
            .to_string(),
        ))
        .unwrap();

    let response = router.clone().oneshot(create).await.unwrap();

    assert_eq!(response.status(), StatusCode::CREATED);

    let body = response.into_body().collect().await.unwrap().to_bytes();
    let raw = std::str::from_utf8(&body).unwrap();

    assert!(!raw.contains("super-secret-token"));
    assert!(!raw.contains("secret-header-val"));

    let created: AgentResponse = serde_json::from_slice(&body).unwrap();

    assert_eq!(created.id, agent_id);
    assert_eq!(created.system_prompt.as_deref(), Some("Be helpful."));

    let conflicting_patch = Request::builder()
        .method(Method::PATCH)
        .uri(format!("/api/agents/{agent_id}"))
        .header(header::COOKIE, session::cookie(Uuid::from_u128(2)))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({ "system_prompt": "New prompt", "clear_system_prompt": true }).to_string(),
        ))
        .unwrap();

    assert_eq!(
        router
            .clone()
            .oneshot(conflicting_patch)
            .await
            .unwrap()
            .status(),
        StatusCode::BAD_REQUEST
    );

    let delete = Request::builder()
        .method(Method::DELETE)
        .uri(format!("/api/agents/{agent_id}"))
        .header(header::COOKIE, session::cookie(Uuid::from_u128(2)))
        .body(Body::empty())
        .unwrap();

    assert_eq!(
        router.oneshot(delete).await.unwrap().status(),
        StatusCode::NO_CONTENT
    );
}

#[tokio::test]
async fn transcript_snapshot_and_sse_stream_sanitize_errors() {
    let admin_id = UserId::from(Uuid::from_u128(2));
    let agent_id = UserId::from(Uuid::from_u128(101));
    let instance_id = PluginInstanceId::from(Uuid::from_u128(50));
    let session_id = AcpSessionId::from(Uuid::from_u128(77));

    let mut users = MockUserRepository::new();

    users.expect_get().returning(move |_, id| {
        if id == admin_id {
            Ok(Some(admin_user(admin_id)))
        } else if id == agent_id {
            Ok(Some(agent_user(agent_id, admin_id)))
        } else {
            Ok(None)
        }
    });

    let mut plugins = MockPluginRepository::new();

    plugins.expect_access_path().returning(move |_, _, _| {
        Ok(vec![InstanceAccess {
            id: instance_id,
            mode: AccessMode::Public,
            member: false,
        }])
    });

    let mut sessions = MockAcpSessionRepository::new();

    sessions.expect_get().returning(move |t, id| {
        Ok(Some(AcpSession {
            tenant_id: t,
            id,
            agent_user_id: agent_id,
            state: AcpSessionState::Ready {
                remote_session_id: "remote-77".into(),
            },
            created_at: Utc::now(),
        }))
    });

    sessions.expect_list().once().returning(move |t, a| {
        Ok(vec![AcpSession {
            tenant_id: t,
            id: session_id,
            agent_user_id: a.unwrap(),
            state: AcpSessionState::Ready {
                remote_session_id: "remote-77".into(),
            },
            created_at: Utc::now(),
        }])
    });

    sessions
        .expect_delete_subscriptions()
        .once()
        .returning(|_, _, _| Ok(1));

    let mut transport = MockAcpClient::new();

    transport.expect_cancel().once().returning(|_, _| Ok(()));

    transport
        .expect_get_transcript()
        .once()
        .returning(move |_, _| {
            let update: SessionUpdate = serde_json::from_value(json!({
                "sessionUpdate": "agent_message_chunk",
                "content": { "type": "text", "text": "hello" }
            }))
            .unwrap();

            Ok(vec![update])
        });

    transport
        .expect_stream_session()
        .once()
        .returning(move |_, _| {
            let update: SessionUpdate = serde_json::from_value(json!({
                "sessionUpdate": "agent_message_chunk",
                "content": { "type": "text", "text": "live" }
            }))
            .unwrap();

            let stream = futures_util::stream::iter(vec![
                Ok(AgentStreamMessage::Event {
                    update: Box::new(update),
                }),
                Ok(AgentStreamMessage::ReplayComplete),
                Err(AcpClientError::Unavailable(anyhow::anyhow!(
                    "internal secret upstream host 10.0.0.1"
                ))),
            ]);

            Ok(Box::pin(stream))
        });

    let router = build_app(users, plugins, sessions, transport);

    // List sessions succeeds for Admin.
    let list_req = Request::builder()
        .method(Method::GET)
        .uri(format!("/api/agents/{agent_id}/sessions"))
        .header(header::COOKIE, session::cookie(Uuid::from_u128(2)))
        .body(Body::empty())
        .unwrap();

    let list_resp = router.clone().oneshot(list_req).await.unwrap();

    assert_eq!(list_resp.status(), StatusCode::OK);

    // JSON snapshot succeeds.
    let snapshot_req = Request::builder()
        .method(Method::GET)
        .uri(format!("/api/agents/sessions/{session_id}/transcript"))
        .header(header::COOKIE, session::cookie(Uuid::from_u128(2)))
        .body(Body::empty())
        .unwrap();

    let snapshot_resp = router.clone().oneshot(snapshot_req).await.unwrap();

    assert_eq!(snapshot_resp.status(), StatusCode::OK);

    let snapshot_body = snapshot_resp
        .into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes();
    let decoded: Vec<SessionUpdate> = serde_json::from_slice(&snapshot_body).unwrap();

    assert_eq!(decoded.len(), 1);

    // SSE stream receives live update, replay complete, and sanitized error frame.
    let sse_req = Request::builder()
        .method(Method::GET)
        .uri(format!(
            "/api/agents/sessions/{session_id}/transcript/stream"
        ))
        .header(header::COOKIE, session::cookie(Uuid::from_u128(2)))
        .body(Body::empty())
        .unwrap();

    let sse_resp = router.clone().oneshot(sse_req).await.unwrap();

    assert_eq!(sse_resp.status(), StatusCode::OK);

    let sse_body = sse_resp.into_body().collect().await.unwrap().to_bytes();
    let sse_text = std::str::from_utf8(&sse_body).unwrap();

    assert!(!sse_text.contains("10.0.0.1"));
    assert!(!sse_text.contains("event:"));

    let frames: Vec<AgentStreamMessage> = sse_text
        .lines()
        .filter_map(|line| line.strip_prefix("data:"))
        .map(|data| serde_json::from_str(data.trim()).unwrap())
        .collect();

    assert_eq!(frames.len(), 3);
    assert!(matches!(frames[0], AgentStreamMessage::Event { .. }));
    assert_eq!(frames[1], AgentStreamMessage::ReplayComplete);

    assert_eq!(
        frames[2],
        AgentStreamMessage::Error {
            message: "Agent stream interrupted".to_owned(),
        }
    );

    // Cancel session succeeds for Admin.
    let cancel_req = Request::builder()
        .method(Method::POST)
        .uri(format!("/api/agents/sessions/{session_id}/cancel"))
        .header(header::COOKIE, session::cookie(Uuid::from_u128(2)))
        .body(Body::empty())
        .unwrap();

    assert_eq!(
        router.oneshot(cancel_req).await.unwrap().status(),
        StatusCode::NO_CONTENT
    );
}

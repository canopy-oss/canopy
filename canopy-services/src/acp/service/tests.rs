use std::{collections::BTreeSet, sync::Arc};

use canopy_acp::{McpServer, MockAcpClient, SessionId, SessionUpdate};
use canopy_protocol::{
    AcpSessionId, AcpSubscriptionId, ApiTokenId, McpScope, PluginInstanceId, PluginPolicy, Scope,
    TenantId, UserId,
};
use canopy_server_repositories::{
    acp_session::{
        AcpSession, AcpSessionState, AcpSessionSubscription, MatchedAcpSessionSubscription,
        MockAcpSessionRepository,
    },
    users::{
        AgentDetails, AgentTransportConfig, HumanDetails, MockUserRepository, User, UserDetails,
        UserKind, UserRole, UserStatus,
    },
};
use chrono::Utc;
use uuid::Uuid;

use crate::{
    acp::{
        AcpEventSubscription, AcpServiceConfig, AcpServiceError, AcpSessionStatus, AgentTransport,
        CreateAgent, InvalidAgentTransport, MockAcpAuthorizer, MockAcpTokenIssuer,
    },
    authn::{AuthenticatedPrincipal, AuthenticationContext, oauth::PublicOrigin},
    tenant::ManagedAccountRole,
    user::{ApiTokenSummary, IssuedApiToken},
};

use super::AcpService;

fn sample_agent(id: UserId) -> User {
    User {
        id,
        display_name: "Helper".into(),
        status: UserStatus::Active,
        role: UserRole::Member,
        revision: 1,
        details: UserDetails::Agent(AgentDetails {
            description: Some("Chat agent".into()),
            system_prompt: Some("Be concise.".into()),
            transport: AgentTransportConfig::AcpHttp {
                endpoint_url: "https://agent.example.test/acp".into(),
                bearer_token: None,
                headers: vec![],
                mcp_token_ttl_seconds: Some(1800),
            },
            created_by: None,
        }),
        created_at: Utc::now(),
    }
}

fn sample_issued_token(session_id: AcpSessionId) -> IssuedApiToken {
    IssuedApiToken {
        token: crate::token::SecretToken::new(format!("canopy_tok_{session_id}")),
        summary: ApiTokenSummary {
            id: ApiTokenId::from(Uuid::from_u128(99)),
            name: format!("acp-{session_id}"),
            token_prefix: "canopy_tok_".into(),
            scopes: vec![Scope::Mcp(McpScope::Access)],
            created_by: None,
            expires_at: None,
            last_used_at: None,
            revoked_at: None,
            created_at: Utc::now(),
        },
    }
}

fn build_service(
    client: MockAcpClient,
    sessions: MockAcpSessionRepository,
    users: MockUserRepository,
    token_issuer: MockAcpTokenIssuer,
    authorizer: MockAcpAuthorizer,
) -> AcpService {
    let config =
        AcpServiceConfig::builder(PublicOrigin::parse("https://canopy.example").unwrap()).build();

    AcpService::new(
        Arc::new(client),
        Arc::new(sessions),
        Arc::new(users),
        Arc::new(token_issuer),
        Arc::new(authorizer),
        config,
    )
}

#[tokio::test]
async fn execute_start_session_mints_mcp_token_creates_remote_session_and_prompts() {
    let tenant_id = TenantId::from(Uuid::from_u128(1));
    let session_id = AcpSessionId::from(Uuid::from_u128(2));
    let agent_id = UserId::from(Uuid::from_u128(3));
    let caller_id = UserId::from(Uuid::from_u128(4));

    let mut users = MockUserRepository::new();

    users
        .expect_get()
        .returning(move |_, _| Ok(Some(sample_agent(agent_id))));

    let mut token_issuer = MockAcpTokenIssuer::new();

    token_issuer
        .expect_issue_agent_token()
        .once()
        .returning(move |_, _, _, sid, _| {
            assert_eq!(sid, session_id);

            Ok(sample_issued_token(sid))
        });

    let mut sessions = MockAcpSessionRepository::new();

    sessions.expect_get().once().returning(move |_, _| {
        Ok(Some(AcpSession {
            tenant_id,
            id: session_id,
            agent_user_id: agent_id,
            state: AcpSessionState::Creating,
            created_at: Utc::now(),
        }))
    });

    sessions
        .expect_update_state()
        .once()
        .withf(move |t, s, state| {
            *t == tenant_id
                && *s == session_id
                && matches!(
                    state,
                    AcpSessionState::Ready { remote_session_id } if remote_session_id == "remote-1"
                )
        })
        .returning(move |t, s, state| {
            Ok(AcpSession {
                tenant_id: t,
                id: s,
                agent_user_id: agent_id,
                state,
                created_at: Utc::now(),
            })
        });

    let mut client = MockAcpClient::new();

    client
        .expect_new_session()
        .once()
        .returning(|_, mcp_servers| {
            assert_eq!(mcp_servers.len(), 1);
            assert!(matches!(mcp_servers[0], McpServer::Http(_)));

            Ok(SessionId::new("remote-1"))
        });

    client
        .expect_prompt()
        .once()
        .returning(|_, remote_id, _, prompt| {
            assert_eq!(remote_id.0.as_ref(), "remote-1");
            assert_eq!(prompt.len(), 1);

            let rendered = serde_json::to_string(&prompt[0]).unwrap();

            assert!(rendered.contains("Be concise."));
            assert!(rendered.contains("Hello agent"));

            Ok(())
        });

    let service = build_service(
        client,
        sessions,
        users,
        token_issuer,
        MockAcpAuthorizer::new(),
    );

    service
        .execute_start_session(tenant_id, session_id, caller_id, "Hello agent", None)
        .await
        .unwrap();
}

#[tokio::test]
async fn execute_start_session_preserves_creating_on_transient_error_and_fails_on_permanent_error()
{
    use canopy_acp::AcpClientError;

    let tenant_id = TenantId::from(Uuid::from_u128(1));
    let session_id = AcpSessionId::from(Uuid::from_u128(2));
    let agent_id = UserId::from(Uuid::from_u128(3));
    let caller_id = UserId::from(Uuid::from_u128(4));

    // Transient Unavailable error must NOT mark the session Failed or delete subscriptions.
    let mut users = MockUserRepository::new();

    users
        .expect_get()
        .returning(move |_, _| Ok(Some(sample_agent(agent_id))));

    let mut token_issuer = MockAcpTokenIssuer::new();

    token_issuer
        .expect_issue_agent_token()
        .once()
        .returning(move |_, _, _, sid, _| Ok(sample_issued_token(sid)));

    let mut sessions = MockAcpSessionRepository::new();

    sessions.expect_get().once().returning(move |_, _| {
        Ok(Some(AcpSession {
            tenant_id,
            id: session_id,
            agent_user_id: agent_id,
            state: AcpSessionState::Creating,
            created_at: Utc::now(),
        }))
    });

    sessions.expect_update_state().never();
    sessions.expect_delete_subscriptions().never();

    let mut client = MockAcpClient::new();

    client.expect_new_session().once().returning(|_, _| {
        Err(AcpClientError::Unavailable(anyhow::anyhow!(
            "agent restarting"
        )))
    });

    let service = build_service(
        client,
        sessions,
        users,
        token_issuer,
        MockAcpAuthorizer::new(),
    );

    let err = service
        .execute_start_session(tenant_id, session_id, caller_id, "Hello", None)
        .await
        .unwrap_err();

    assert!(matches!(err, AcpServiceError::Transport(_)));

    // Permanent Unauthorized error marks the session Failed and clears subscriptions.
    let mut users = MockUserRepository::new();

    users
        .expect_get()
        .returning(move |_, _| Ok(Some(sample_agent(agent_id))));

    let mut token_issuer = MockAcpTokenIssuer::new();

    token_issuer
        .expect_issue_agent_token()
        .once()
        .returning(move |_, _, _, sid, _| Ok(sample_issued_token(sid)));

    let mut sessions = MockAcpSessionRepository::new();

    sessions.expect_get().once().returning(move |_, _| {
        Ok(Some(AcpSession {
            tenant_id,
            id: session_id,
            agent_user_id: agent_id,
            state: AcpSessionState::Creating,
            created_at: Utc::now(),
        }))
    });

    sessions
        .expect_update_state()
        .once()
        .withf(move |t, s, state| {
            *t == tenant_id && *s == session_id && *state == AcpSessionState::Failed
        })
        .returning(move |t, s, state| {
            Ok(AcpSession {
                tenant_id: t,
                id: s,
                agent_user_id: agent_id,
                state,
                created_at: Utc::now(),
            })
        });

    sessions
        .expect_delete_subscriptions()
        .once()
        .returning(|_, _, _| Ok(1));

    let mut client = MockAcpClient::new();

    client
        .expect_new_session()
        .once()
        .returning(|_, _| Err(AcpClientError::Unauthorized(anyhow::anyhow!("bad token"))));

    let service = build_service(
        client,
        sessions,
        users,
        token_issuer,
        MockAcpAuthorizer::new(),
    );

    let err = service
        .execute_start_session(tenant_id, session_id, caller_id, "Hello", None)
        .await
        .unwrap_err();

    assert!(matches!(err, AcpServiceError::Internal(_)));
}

#[tokio::test]
async fn deliver_event_skips_self_events_and_applies_filter() {
    let tenant_id = TenantId::from(Uuid::from_u128(1));
    let session_id = AcpSessionId::from(Uuid::from_u128(2));
    let agent_id = UserId::from(Uuid::from_u128(3));
    let bob_id = UserId::from(Uuid::from_u128(4));
    let instance_id = PluginInstanceId::from(Uuid::from_u128(5));
    let sub_id = AcpSubscriptionId::from(Uuid::from_u128(6));

    let session = AcpSession {
        tenant_id,
        id: session_id,
        agent_user_id: agent_id,
        state: AcpSessionState::Ready {
            remote_session_id: "remote-1".into(),
        },
        created_at: Utc::now(),
    };

    let filter = serde_json::from_value(serde_json::json!({ "approval_id": "apr_1" })).unwrap();

    let sub = AcpSessionSubscription {
        tenant_id,
        id: sub_id,
        session_id,
        plugin_instance_id: instance_id,
        event_name: Some("approval_resolved".into()),
        filter: Some(filter),
        created_at: Utc::now(),
    };

    let mut sessions = MockAcpSessionRepository::new();

    let s1 = session.clone();
    let sub1 = sub.clone();

    sessions
        .expect_find_matching_subscriptions()
        .times(3)
        .returning(move |_, _, _| {
            Ok(vec![MatchedAcpSessionSubscription {
                session: s1.clone(),
                subscription: sub1.clone(),
            }])
        });

    let mut users = MockUserRepository::new();

    users
        .expect_get()
        .returning(move |_, _| Ok(Some(sample_agent(agent_id))));

    let token_issuer = MockAcpTokenIssuer::new();

    let mut authorizer = MockAcpAuthorizer::new();

    authorizer
        .expect_authorize_plugin_instance()
        .once()
        .returning(|_, _, _| Ok(()));

    authorizer
        .expect_authorize_policy()
        .once()
        .returning(|_, _, _| Ok(()));

    let service = build_service(
        MockAcpClient::new(),
        sessions,
        users,
        token_issuer,
        authorizer,
    );

    let self_triggered = service
        .matching_event_prompts(
            tenant_id,
            instance_id,
            agent_id,
            "approval_resolved",
            &serde_json::json!({ "approval_id": "apr_1" }),
            &PluginPolicy::Public,
        )
        .await
        .unwrap();

    assert!(self_triggered.is_empty());

    let filtered_out = service
        .matching_event_prompts(
            tenant_id,
            instance_id,
            bob_id,
            "approval_resolved",
            &serde_json::json!({ "approval_id": "apr_other" }),
            &PluginPolicy::Public,
        )
        .await
        .unwrap();

    assert!(filtered_out.is_empty());

    let matched = service
        .matching_event_prompts(
            tenant_id,
            instance_id,
            bob_id,
            "approval_resolved",
            &serde_json::json!({ "approval_id": "apr_1", "decision": "approved" }),
            &PluginPolicy::Public,
        )
        .await
        .unwrap();

    assert_eq!(matched.len(), 1);
    assert_eq!(matched[0].0, session_id);
    assert!(matched[0].1.contains("approval_resolved"));
    assert!(matched[0].1.contains("apr_1"));
}

#[tokio::test]
async fn subscribe_events_requires_acp_session_principal() {
    let tenant_id = TenantId::from(Uuid::from_u128(1));
    let user_id = UserId::from(Uuid::from_u128(2));
    let instance_id = PluginInstanceId::from(Uuid::from_u128(3));

    let service = build_service(
        MockAcpClient::new(),
        MockAcpSessionRepository::new(),
        MockUserRepository::new(),
        MockAcpTokenIssuer::new(),
        MockAcpAuthorizer::new(),
    );

    let human = AuthenticatedPrincipal::session(tenant_id, user_id, Uuid::from_u128(99));

    let err = service
        .subscribe_events(&human, instance_id, AcpEventSubscription::default())
        .await
        .unwrap_err();

    assert!(matches!(err, AcpServiceError::Forbidden));

    let non_session_token = AuthenticatedPrincipal {
        tenant_id,
        user_id,
        authentication: AuthenticationContext::ApiToken {
            token_id: ApiTokenId::from(Uuid::from_u128(10)),
            scopes: BTreeSet::from([Scope::Mcp(McpScope::Access)]),
            acp_session_id: None,
        },
    };

    let err = service
        .list_subscriptions(&non_session_token, None)
        .await
        .unwrap_err();

    assert!(matches!(err, AcpServiceError::Forbidden));
}

#[tokio::test]
async fn admin_can_list_read_transcript_and_cancel_session() {
    let tenant_id = TenantId::from(Uuid::from_u128(1));
    let admin_id = UserId::from(Uuid::from_u128(2));
    let agent_id = UserId::from(Uuid::from_u128(3));
    let session_id = AcpSessionId::from(Uuid::from_u128(4));

    let session = AcpSession {
        tenant_id,
        id: session_id,
        agent_user_id: agent_id,
        state: AcpSessionState::Ready {
            remote_session_id: "remote-1".into(),
        },
        created_at: Utc::now(),
    };

    let mut users = MockUserRepository::new();

    users
        .expect_get()
        .returning(move |_, _| Ok(Some(sample_agent(agent_id))));

    let mut authorizer = MockAcpAuthorizer::new();

    authorizer
        .expect_authorize_tenant_manager()
        .times(3)
        .returning(|_, _| Ok(()));

    let mut sessions = MockAcpSessionRepository::new();

    let listed_session = session.clone();

    sessions
        .expect_list()
        .once()
        .returning(move |_, _| Ok(vec![listed_session.clone()]));

    let fetched_session = session.clone();

    sessions
        .expect_get()
        .returning(move |_, _| Ok(Some(fetched_session.clone())));

    sessions
        .expect_delete_subscriptions()
        .once()
        .returning(|_, _, _| Ok(2));

    let mut client = MockAcpClient::new();

    let update: SessionUpdate = serde_json::from_value(serde_json::json!({
        "sessionUpdate": "agent_message_chunk",
        "content": { "type": "text", "text": "hello" }
    }))
    .unwrap();

    let returned_update = update.clone();

    client
        .expect_get_transcript()
        .once()
        .returning(move |_, _| Ok(vec![returned_update.clone()]));

    client.expect_cancel().once().returning(|_, _| Ok(()));

    let service = build_service(
        client,
        sessions,
        users,
        MockAcpTokenIssuer::new(),
        authorizer,
    );

    let admin = AuthenticatedPrincipal::session(tenant_id, admin_id, Uuid::from_u128(99));

    let summaries = service.list_sessions(&admin, agent_id).await.unwrap();

    assert_eq!(summaries.len(), 1);
    assert_eq!(summaries[0].status, AcpSessionStatus::Ready);

    let transcript = service.get_transcript(&admin, session_id).await.unwrap();

    assert_eq!(transcript, vec![update]);

    service.cancel_session(&admin, session_id).await.unwrap();
}

#[tokio::test]
async fn agent_crud_enforces_admin_role_and_transport_policy() {
    let tenant_id = TenantId::from(Uuid::from_u128(1));
    let admin_id = UserId::from(Uuid::from_u128(10));
    let human_id = UserId::from(Uuid::from_u128(11));
    let agent_id = UserId::from(Uuid::from_u128(12));

    let mut authorizer = MockAcpAuthorizer::new();

    authorizer
        .expect_authorize_tenant_manager()
        .times(5)
        .returning(|_, _| Ok(()));

    let mut users = MockUserRepository::new();

    users.expect_get().returning(move |_, id| {
        if id == human_id {
            Ok(Some(User {
                id: human_id,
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
            }))
        } else if id == agent_id {
            Ok(Some(sample_agent(agent_id)))
        } else {
            Ok(None)
        }
    });

    users
        .expect_create()
        .once()
        .returning(move |_, _| Ok(sample_agent(agent_id)));

    users.expect_list().once().returning(move |_, kind| {
        assert_eq!(kind, Some(UserKind::Agent));

        Ok(vec![sample_agent(agent_id)])
    });

    users.expect_delete().once().returning(move |_, id| {
        assert_eq!(id, agent_id);

        Ok(Some(sample_agent(agent_id)))
    });

    let service = build_service(
        MockAcpClient::new(),
        MockAcpSessionRepository::new(),
        users,
        MockAcpTokenIssuer::new(),
        authorizer,
    );

    let admin = AuthenticatedPrincipal::session(tenant_id, admin_id, Uuid::from_u128(1));

    // Stdio is disallowed by default config.
    let stdio_err = service
        .create_agent(
            &admin,
            CreateAgent {
                display_name: "Stdio Bot".parse().unwrap(),
                description: None,
                system_prompt: None,
                transport: AgentTransport::acp_stdio("agent-bin", vec![], vec![], None).unwrap(),
                role: ManagedAccountRole::Member,
            },
        )
        .await
        .unwrap_err();

    assert!(matches!(
        stdio_err,
        AcpServiceError::InvalidAgentTransport(InvalidAgentTransport::StdioNotAllowed)
    ));

    let transport = AgentTransport::acp_http(
        "https://agent.example.com/acp",
        Some("tok".into()),
        vec![],
        Some(3600),
    )
    .unwrap();

    let created = service
        .create_agent(
            &admin,
            CreateAgent {
                display_name: "Bot".parse().unwrap(),
                description: Some("Automation agent".parse().unwrap()),
                system_prompt: Some("You are helpful.".parse().unwrap()),
                transport,
                role: ManagedAccountRole::Member,
            },
        )
        .await
        .unwrap();

    assert_eq!(created.id, agent_id);

    let listed = service.list_agents(&admin).await.unwrap();

    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, agent_id);

    assert!(matches!(
        service.delete_agent(&admin, human_id).await,
        Err(AcpServiceError::NotFound)
    ));

    service.delete_agent(&admin, agent_id).await.unwrap();
}

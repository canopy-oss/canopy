use std::sync::Arc;

use canopy_protocol::{ApiScope, McpScope, Scope, TenantId, UserId};
use canopy_server_repositories::{
    tenant::{AuthConfig, MockTenantRepository, Tenant, TenantOidcConfig},
    users::{
        AgentDetails, AgentTransportConfig, ApiToken, HumanDetails, MockUserRepository,
        ServiceAccountDetails, User, UserDetails, UserKind, UserRole, UserStatus,
    },
};
use chrono::{Duration, Utc};
use uuid::Uuid;

use crate::{
    authn::{
        AccountVerifier,
        oauth::{MockOAuthServer, OAuthConfig, OAuthResourceService},
    },
    token::MockTokenFactory,
};

use super::*;

fn tenant_id() -> TenantId {
    TenantId::from(Uuid::from_u128(1))
}

fn user_id(n: u128) -> UserId {
    UserId::from(Uuid::from_u128(n))
}

fn sample_user(id: UserId, kind: UserKind, role: UserRole, status: UserStatus) -> User {
    let now = Utc::now();

    let details = match kind {
        UserKind::Human => UserDetails::Human(HumanDetails {
            email: "alice@example.com".into(),
            email_verified: true,
            avatar_url: None,
        }),
        UserKind::ServiceAccount => UserDetails::ServiceAccount(ServiceAccountDetails {
            description: None,
            created_by: None,
        }),
        UserKind::Agent => UserDetails::Agent(AgentDetails {
            description: None,
            system_prompt: None,
            transport: AgentTransportConfig::AcpHttp {
                endpoint_url: "https://agent.example.com/acp".into(),
                bearer_token: None,
                headers: vec![],
                mcp_token_ttl_seconds: None,
            },
            created_by: None,
        }),
    };

    User {
        id,
        display_name: "Alice".into(),
        status,
        role,
        revision: 1,
        details,
        created_at: now,
    }
}

fn enabled_tenants() -> Arc<MockTenantRepository> {
    let mut tenants = MockTenantRepository::new();

    tenants.expect_get().returning(|id| {
        Ok(Some(Tenant {
            id,
            slug: "acme".parse().unwrap(),
            root_plugin_instance: None,
            auth: AuthConfig::Oidc(TenantOidcConfig {
                issuer_url: "https://idp.example".into(),
                client_id: "canopy".into(),
                client_secret: "secret".into(),
                redirect_uri: "https://canopy.example/api/auth/callback".into(),
                max_age_seconds: None,
            }),
        }))
    });

    Arc::new(tenants)
}

fn bearer_service(users: Arc<MockUserRepository>) -> BearerAuthService {
    let mut tokens = MockTokenFactory::new();

    tokens
        .expect_matches()
        .returning(|prefix, raw| raw.starts_with(prefix));

    tokens
        .expect_hash()
        .returning(|raw| raw.as_bytes().to_vec());

    let accounts = AccountVerifier::new(users.clone(), enabled_tenants());
    let config = OAuthConfig::builder("https://canopy.example.com").build();
    let oauth_server = MockOAuthServer::new();

    let oauth = Arc::new(OAuthResourceService::new(
        config,
        Arc::new(oauth_server),
        accounts.clone(),
    ));

    BearerAuthService::new(oauth, users, accounts, Arc::new(tokens))
}

#[tokio::test]
async fn authenticate_validates_hash_expiry_revocation_account_and_scopes() {
    let raw = format!("{API_TOKEN_PREFIX}test-secret-value-0123456789");
    let hash = raw.as_bytes().to_vec();
    let now = Utc::now();

    let base = ApiToken {
        id: Uuid::from_u128(50).into(),
        tenant_id: tenant_id(),
        user_id: user_id(2),
        name: "bot".into(),
        token_prefix: raw.chars().take(12).collect(),
        token_hash: hash.clone(),
        scopes: vec![Scope::Api(ApiScope::Read), Scope::Mcp(McpScope::Access)],
        expires_at: Some(now + Duration::hours(1)),
        revoked_at: None,
        last_used_at: None,
        created_at: now,
        created_by: None,
        acp_session_id: None,
    };

    let mut users = MockUserRepository::new();
    let stored_clone = base.clone();

    users
        .expect_find_api_token_by_hash()
        .returning(move |presented| {
            if presented == stored_clone.token_hash.as_slice() {
                Ok(Some(stored_clone.clone()))
            } else {
                Ok(None)
            }
        });

    users
        .expect_touch_api_token_last_used()
        .returning(|_, _, _| Ok(()));

    users.expect_get().returning(|_, id| {
        Ok(Some(sample_user(
            id,
            UserKind::ServiceAccount,
            UserRole::Member,
            UserStatus::Active,
        )))
    });

    let service = bearer_service(Arc::new(users));

    let principal = service
        .authenticate_api_token(&raw, Scope::Mcp(McpScope::Access))
        .await
        .unwrap();

    assert_eq!(principal.user_id, user_id(2));
    assert!(principal.has_scope(Scope::Api(ApiScope::Read)));
    assert!(principal.has_scope(Scope::Mcp(McpScope::Access)));
    assert!(!principal.has_scope(Scope::Api(ApiScope::Write)));

    assert!(matches!(
        service
            .authenticate_api_token(&raw, Scope::Api(ApiScope::Write))
            .await,
        Err(BearerAuthError::InsufficientScope)
    ));

    assert!(matches!(
        service
            .authenticate_api_token(
                &format!("{API_TOKEN_PREFIX}unknown"),
                Scope::Api(ApiScope::Read)
            )
            .await,
        Err(BearerAuthError::InvalidToken)
    ));

    assert!(matches!(
        service
            .authenticate_api_token("not-a-cnp-token", Scope::Api(ApiScope::Read))
            .await,
        Err(BearerAuthError::InvalidToken)
    ));

    // Expired, revoked, and inactive-user tokens must all be rejected as InvalidToken.
    for (expired, revoked, status) in [
        (true, false, UserStatus::Active),
        (false, true, UserStatus::Active),
        (false, false, UserStatus::Inactive),
    ] {
        let mut candidate = base.clone();

        if expired {
            candidate.expires_at = Some(now - Duration::seconds(1));
        }

        if revoked {
            candidate.revoked_at = Some(now);
        }

        let mut users = MockUserRepository::new();

        users
            .expect_find_api_token_by_hash()
            .returning(move |_| Ok(Some(candidate.clone())));

        users.expect_get().returning(move |_, id| {
            Ok(Some(sample_user(
                id,
                UserKind::ServiceAccount,
                UserRole::Member,
                status,
            )))
        });

        let service = bearer_service(Arc::new(users));

        assert!(matches!(
            service
                .authenticate_api_token(&raw, Scope::Api(ApiScope::Read))
                .await,
            Err(BearerAuthError::InvalidToken)
        ));
    }
}

#[tokio::test]
async fn bearer_auth_service_routes_api_tokens_without_calling_oauth_introspect() {
    let raw = format!("{API_TOKEN_PREFIX}routed-secret-0123456789");
    let hash = raw.as_bytes().to_vec();
    let now = Utc::now();

    let mut users = MockUserRepository::new();

    users.expect_find_api_token_by_hash().returning(move |_| {
        Ok(Some(ApiToken {
            id: Uuid::from_u128(60).into(),
            tenant_id: tenant_id(),
            user_id: user_id(2),
            name: "agent".into(),
            token_prefix: raw.chars().take(12).collect(),
            token_hash: hash.clone(),
            scopes: vec![Scope::Api(ApiScope::Read), Scope::Mcp(McpScope::Access)],
            expires_at: None,
            revoked_at: None,
            last_used_at: None,
            created_at: now,
            created_by: None,
            acp_session_id: None,
        }))
    });

    users
        .expect_touch_api_token_last_used()
        .returning(|_, _, _| Ok(()));

    users.expect_get().returning(|_, id| {
        Ok(Some(sample_user(
            id,
            UserKind::ServiceAccount,
            UserRole::Member,
            UserStatus::Active,
        )))
    });

    let bearer = bearer_service(Arc::new(users));

    assert!(
        bearer
            .authenticate_api(
                &format!("{API_TOKEN_PREFIX}routed-secret-0123456789"),
                ApiScope::Read
            )
            .await
            .is_ok()
    );

    assert!(
        bearer
            .authenticate_mcp(&format!("{API_TOKEN_PREFIX}routed-secret-0123456789"))
            .await
            .is_ok()
    );
}

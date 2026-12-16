use std::{collections::BTreeSet, sync::Arc};

use canopy_protocol::{ApiScope, McpScope, Scope, TenantId, UserId};
use canopy_server_repositories::{
    api_token::{ApiToken, MockApiTokenRepository},
    tenant::{AuthConfig, MockTenantRepository, Tenant, TenantOidcConfig},
    users::{MockUserRepository, Profile, User, UserKind, UserRole, UserStatus},
};
use chrono::{Duration, Utc};
use oauth_as::{ClientId, ScopeSet};
use uuid::Uuid;

use crate::authn::{
    AccountVerifier, AuthenticatedPrincipal, AuthenticationContext,
    oauth::{MockOAuthServer, OAuthConfig, OAuthResourceService},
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

    User {
        id,
        kind,
        status,
        role,
        revision: 1,
        profile: Profile {
            display_name: "Alice".into(),
            email: if kind == UserKind::Human {
                "alice@example.com".into()
            } else {
                String::new()
            },
            email_verified: kind == UserKind::Human,
            avatar_url: None,
        },
        description: None,
        created_by: None,
        created_at: now,
        profile_synced_at: now,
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

#[tokio::test]
async fn personal_token_operations_require_active_human_session_and_role_scopes() {
    let mut users = MockUserRepository::new();

    users.expect_get().returning(|_, id| {
        Ok(Some(sample_user(
            id,
            UserKind::Human,
            UserRole::Member,
            UserStatus::Active,
        )))
    });

    let mut repo = MockApiTokenRepository::new();

    repo.expect_create().returning(Ok);
    repo.expect_list_for_user().returning(|_, _| Ok(vec![]));
    repo.expect_revoke().returning(|_, _, _, _| Ok(true));

    let service = ApiTokenService::new(
        Arc::new(repo),
        AccountVerifier::new(Arc::new(users), enabled_tenants()),
    );

    let oauth_principal = AuthenticatedPrincipal {
        tenant_id: tenant_id(),
        user_id: user_id(2),
        authentication: AuthenticationContext::OAuth {
            client_id: ClientId::new("canopy-cli"),
            scopes: ScopeSet::parse("api:read api:write").unwrap(),
            family_id: None,
            token_id: "tok".into(),
        },
    };

    let request = CreateApiToken {
        name: "cli".parse().unwrap(),
        scopes: BTreeSet::from([Scope::Api(ApiScope::Read)]),
        expires_at: None,
    };

    assert!(matches!(
        service
            .create_personal_token(&oauth_principal, request.clone())
            .await,
        Err(ApiTokenServiceError::SessionRequired)
    ));

    assert!(matches!(
        service.list_personal_tokens(&oauth_principal).await,
        Err(ApiTokenServiceError::SessionRequired)
    ));

    assert!(matches!(
        service
            .revoke_personal_token(&oauth_principal, Uuid::from_u128(1).into())
            .await,
        Err(ApiTokenServiceError::SessionRequired)
    ));

    let session = AuthenticatedPrincipal::session(tenant_id(), user_id(2), Uuid::from_u128(9));

    let admin_request = CreateApiToken {
        name: "admin-pat".parse().unwrap(),
        scopes: BTreeSet::from([Scope::Api(ApiScope::AdminRead)]),
        expires_at: None,
    };

    assert!(matches!(
        service.create_personal_token(&session, admin_request).await,
        Err(ApiTokenServiceError::ForbiddenScope)
    ));

    let past_request = CreateApiToken {
        name: "expired".parse().unwrap(),
        scopes: BTreeSet::from([Scope::Api(ApiScope::Read)]),
        expires_at: Some(Utc::now() - Duration::minutes(1)),
    };

    assert!(matches!(
        service.create_personal_token(&session, past_request).await,
        Err(ApiTokenServiceError::InvalidExpiration)
    ));

    let issued = service
        .create_personal_token(&session, request)
        .await
        .unwrap();

    assert!(is_api_token(&issued.token));
    assert_eq!(issued.summary.name, "cli");
    assert_eq!(issued.summary.scopes, vec![Scope::Api(ApiScope::Read)]);

    assert!(
        service
            .list_personal_tokens(&session)
            .await
            .unwrap()
            .is_empty()
    );

    assert!(
        service
            .revoke_personal_token(&session, issued.summary.id)
            .await
            .is_ok()
    );
}

#[tokio::test]
async fn authenticate_validates_hash_expiry_revocation_account_and_scopes() {
    let raw = format!("{API_TOKEN_PREFIX}test-secret-value-0123456789");
    let hash = api_token_hash(&raw);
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
    };

    let mut repo = MockApiTokenRepository::new();
    let stored_clone = base.clone();

    repo.expect_find_by_hash().returning(move |presented| {
        if presented == stored_clone.token_hash.as_slice() {
            Ok(Some(stored_clone.clone()))
        } else {
            Ok(None)
        }
    });

    repo.expect_touch_last_used().returning(|_, _, _| Ok(()));

    let mut users = MockUserRepository::new();

    users.expect_get().returning(|_, id| {
        Ok(Some(sample_user(
            id,
            UserKind::ServiceAccount,
            UserRole::Member,
            UserStatus::Active,
        )))
    });

    let service = ApiTokenService::new(
        Arc::new(repo),
        AccountVerifier::new(Arc::new(users), enabled_tenants()),
    );

    let principal = service
        .authenticate(&raw, Scope::Mcp(McpScope::Access))
        .await
        .unwrap();

    assert_eq!(principal.user_id, user_id(2));
    assert!(principal.has_scope(Scope::Api(ApiScope::Read)));
    assert!(principal.has_scope(Scope::Mcp(McpScope::Access)));
    assert!(!principal.has_scope(Scope::Api(ApiScope::Write)));

    assert!(matches!(
        service
            .authenticate(&raw, Scope::Api(ApiScope::Write))
            .await,
        Err(BearerAuthError::InsufficientScope)
    ));

    assert!(matches!(
        service
            .authenticate(
                &format!("{API_TOKEN_PREFIX}unknown"),
                Scope::Api(ApiScope::Read)
            )
            .await,
        Err(BearerAuthError::InvalidToken)
    ));

    assert!(matches!(
        service
            .authenticate("not-a-cnp-token", Scope::Api(ApiScope::Read))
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

        let mut repo = MockApiTokenRepository::new();

        repo.expect_find_by_hash()
            .returning(move |_| Ok(Some(candidate.clone())));

        let mut users = MockUserRepository::new();

        users.expect_get().returning(move |_, id| {
            Ok(Some(sample_user(
                id,
                UserKind::ServiceAccount,
                UserRole::Member,
                status,
            )))
        });

        let service = ApiTokenService::new(
            Arc::new(repo),
            AccountVerifier::new(Arc::new(users), enabled_tenants()),
        );

        assert!(matches!(
            service.authenticate(&raw, Scope::Api(ApiScope::Read)).await,
            Err(BearerAuthError::InvalidToken)
        ));
    }
}

#[tokio::test]
async fn bearer_auth_service_routes_api_tokens_without_calling_oauth_introspect() {
    let raw = format!("{API_TOKEN_PREFIX}routed-secret-0123456789");
    let hash = api_token_hash(&raw);
    let now = Utc::now();

    let mut repo = MockApiTokenRepository::new();

    repo.expect_find_by_hash().returning(move |_| {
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
        }))
    });

    repo.expect_touch_last_used().returning(|_, _, _| Ok(()));

    let mut users = MockUserRepository::new();

    users.expect_get().returning(|_, id| {
        Ok(Some(sample_user(
            id,
            UserKind::ServiceAccount,
            UserRole::Member,
            UserStatus::Active,
        )))
    });

    let accounts = AccountVerifier::new(Arc::new(users), enabled_tenants());
    let api_tokens = Arc::new(ApiTokenService::new(Arc::new(repo), accounts.clone()));

    let config = OAuthConfig::builder("https://canopy.example.com").build();
    let oauth_server = MockOAuthServer::new();
    let oauth = Arc::new(OAuthResourceService::new(
        config,
        Arc::new(oauth_server),
        accounts,
    ));

    let bearer = BearerAuthService::new(oauth, api_tokens);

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

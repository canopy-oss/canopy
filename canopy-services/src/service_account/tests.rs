use std::{collections::BTreeSet, sync::Arc};

use canopy_protocol::{ApiScope, McpScope, Scope, TenantId, UserId};
use canopy_server_repositories::{
    api_token::MockApiTokenRepository,
    plugin::MockPluginRepository,
    tenant::{AuthConfig, MockTenantRepository, Tenant, TenantOidcConfig},
    users::{MockUserRepository, Profile, User, UserKind, UserRole, UserStatus},
};
use chrono::Utc;
use oauth_as::{ClientId, ScopeSet};
use uuid::Uuid;

use crate::{
    authn::api_token::{ApiTokenService, CreateApiToken},
    authn::{AccountVerifier, AuthenticatedPrincipal, AuthenticationContext},
    authz::AuthorizationService,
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
            display_name: "Bot".into(),
            email: if kind == UserKind::Human {
                "admin@example.com".into()
            } else {
                String::new()
            },
            email_verified: kind == UserKind::Human,
            avatar_url: None,
        },
        description: Some("Automation bot".into()),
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
async fn member_service_account_cannot_receive_admin_scoped_tokens() {
    let admin_id = user_id(10);
    let sa_id = user_id(20);

    let mut users = MockUserRepository::new();

    users.expect_get().returning(move |_, id| {
        if id == admin_id {
            Ok(Some(sample_user(
                id,
                UserKind::Human,
                UserRole::Admin,
                UserStatus::Active,
            )))
        } else if id == sa_id {
            Ok(Some(sample_user(
                id,
                UserKind::ServiceAccount,
                UserRole::Member,
                UserStatus::Active,
            )))
        } else {
            Ok(None)
        }
    });

    let users = Arc::new(users);
    let tenants = enabled_tenants();
    let mut token_repo = MockApiTokenRepository::new();

    token_repo.expect_create().returning(Ok);

    let api_tokens = Arc::new(ApiTokenService::new(
        Arc::new(token_repo),
        AccountVerifier::new(users.clone(), tenants.clone()),
    ));

    let authz = Arc::new(AuthorizationService::new(
        users.clone(),
        tenants,
        Arc::new(MockPluginRepository::new()),
    ));

    let service = ServiceAccountService::new(users, authz, api_tokens);
    let admin = AuthenticatedPrincipal::session(tenant_id(), admin_id, Uuid::from_u128(99));

    let forbidden = service
        .create_token(
            &admin,
            sa_id,
            CreateApiToken {
                name: "too-broad".parse().unwrap(),
                scopes: BTreeSet::from([Scope::Api(ApiScope::AdminRead)]),
                expires_at: None,
            },
        )
        .await;

    assert!(matches!(
        forbidden,
        Err(ServiceAccountServiceError::ForbiddenScope)
    ));

    let issued = service
        .create_token(
            &admin,
            sa_id,
            CreateApiToken {
                name: "mcp-bot".parse().unwrap(),
                scopes: BTreeSet::from([Scope::Api(ApiScope::Read), Scope::Mcp(McpScope::Access)]),
                expires_at: None,
            },
        )
        .await
        .unwrap();

    assert_eq!(issued.summary.name, "mcp-bot");
    assert_eq!(issued.summary.created_by, Some(admin_id));
}

#[tokio::test]
async fn service_account_delete_refuses_human_users() {
    let admin_id = user_id(10);
    let human_id = user_id(11);

    let mut users = MockUserRepository::new();

    users.expect_get().returning(move |_, id| {
        Ok(Some(sample_user(
            id,
            UserKind::Human,
            if id == admin_id {
                UserRole::Owner
            } else {
                UserRole::Member
            },
            UserStatus::Active,
        )))
    });

    users
        .expect_delete_service_account()
        .returning(|_, _| Ok(None));

    let users = Arc::new(users);
    let tenants = enabled_tenants();

    let api_tokens = Arc::new(ApiTokenService::new(
        Arc::new(MockApiTokenRepository::new()),
        AccountVerifier::new(users.clone(), tenants.clone()),
    ));

    let authz = Arc::new(AuthorizationService::new(
        users.clone(),
        tenants,
        Arc::new(MockPluginRepository::new()),
    ));

    let service = ServiceAccountService::new(users, authz, api_tokens);
    let admin = AuthenticatedPrincipal::session(tenant_id(), admin_id, Uuid::from_u128(99));

    assert!(matches!(
        service.delete(&admin, human_id).await,
        Err(ServiceAccountServiceError::NotFound)
    ));
}

#[tokio::test]
async fn service_account_operations_enforce_roles_scopes_and_active_status() {
    let admin_id = user_id(10);
    let member_id = user_id(11);
    let inactive_sa_id = user_id(21);

    let mut users = MockUserRepository::new();

    users.expect_get().returning(move |_, id| {
        if id == admin_id {
            Ok(Some(sample_user(
                id,
                UserKind::Human,
                UserRole::Admin,
                UserStatus::Active,
            )))
        } else if id == member_id {
            Ok(Some(sample_user(
                id,
                UserKind::Human,
                UserRole::Member,
                UserStatus::Active,
            )))
        } else if id == inactive_sa_id {
            Ok(Some(sample_user(
                id,
                UserKind::ServiceAccount,
                UserRole::Member,
                UserStatus::Inactive,
            )))
        } else {
            Ok(None)
        }
    });

    users.expect_list_service_accounts().returning(move |_| {
        Ok(vec![sample_user(
            inactive_sa_id,
            UserKind::ServiceAccount,
            UserRole::Member,
            UserStatus::Inactive,
        )])
    });

    let users = Arc::new(users);
    let tenants = enabled_tenants();

    let api_tokens = Arc::new(ApiTokenService::new(
        Arc::new(MockApiTokenRepository::new()),
        AccountVerifier::new(users.clone(), tenants.clone()),
    ));

    let authz = Arc::new(AuthorizationService::new(
        users.clone(),
        tenants,
        Arc::new(MockPluginRepository::new()),
    ));

    let service = ServiceAccountService::new(users, authz, api_tokens);

    let member = AuthenticatedPrincipal::session(tenant_id(), member_id, Uuid::from_u128(1));

    assert!(matches!(
        service.list(&member).await,
        Err(ServiceAccountServiceError::Forbidden)
    ));

    let narrow_oauth = AuthenticatedPrincipal {
        tenant_id: tenant_id(),
        user_id: admin_id,
        authentication: AuthenticationContext::OAuth {
            client_id: ClientId::new("canopy-cli"),
            scopes: ScopeSet::parse("api:read api:write").unwrap(),
            family_id: None,
            token_id: "tok".into(),
        },
    };

    assert!(matches!(
        service.list(&narrow_oauth).await,
        Err(ServiceAccountServiceError::InsufficientScope(
            ApiScope::AdminRead
        ))
    ));

    let admin = AuthenticatedPrincipal::session(tenant_id(), admin_id, Uuid::from_u128(2));

    assert_eq!(service.list(&admin).await.unwrap().len(), 1);

    let err = service
        .create_token(
            &admin,
            inactive_sa_id,
            CreateApiToken {
                name: "bot".parse().unwrap(),
                scopes: BTreeSet::from([Scope::Api(ApiScope::Read)]),
                expires_at: None,
            },
        )
        .await;

    assert!(matches!(
        err,
        Err(ServiceAccountServiceError::InactiveServiceAccount)
    ));
}

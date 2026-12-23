use std::collections::BTreeSet;

use canopy_protocol::{ApiScope, Scope};
use canopy_server_repositories::{
    tenant::{AuthConfig, MockTenantRepository, Tenant, TenantOidcConfig},
    users::{HumanDetails, MockUserRepository, User, UserDetails},
};
use chrono::{Duration, Utc};
use mockall::predicate::eq;
use oauth_as::{ClientId, ScopeSet};
use uuid::Uuid;

use crate::{
    authn::{AccountVerifier, AuthenticatedPrincipal, AuthenticationContext},
    token::{MockTokenFactory, PublicToken, SecretToken},
};

use super::*;

fn user() -> User {
    let now = Utc::now();

    User {
        id: Uuid::from_u128(2).into(),
        display_name: "Alice".into(),
        status: UserStatus::Active,
        role: UserRole::Member,
        revision: 7,
        details: UserDetails::Human(HumanDetails {
            email: "alice@example.com".into(),
            email_verified: true,
        }),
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

fn user_service(repository: MockUserRepository) -> UserService {
    user_service_with_tokens(repository, MockTokenFactory::new())
}

fn user_service_with_tokens(
    repository: MockUserRepository,
    tokens: MockTokenFactory,
) -> UserService {
    let repository = Arc::new(repository);
    let accounts = AccountVerifier::new(repository.clone(), enabled_tenants());

    UserService::new(
        repository,
        accounts,
        Arc::new(tokens),
        Arc::new(crate::object_storage::MockObjectStorage::new()),
    )
}

#[tokio::test]
async fn reads_only_the_requested_user_within_the_verified_tenant() {
    let tenant_id = Uuid::from_u128(1).into();
    let mut repository = MockUserRepository::new();

    repository
        .expect_get()
        .with(eq(tenant_id), eq(user().id))
        .once()
        .return_once(|_, _| Ok(Some(user())));

    let service = user_service(repository);

    let profile = service
        .get_profile(&AuthenticatedPrincipal::session(
            tenant_id,
            user().id,
            Uuid::nil(),
        ))
        .await
        .unwrap();

    assert_eq!(
        profile,
        UserProfile {
            user_id: user().id,
            kind: UserKind::Human,
            role: user().role,
            status: UserStatus::Active,
            display_name: "Alice".into(),
            email: Some("alice@example.com".into()),
            description: None,
        }
    );
}

#[tokio::test]
async fn missing_and_inactive_users_do_not_return_profiles() {
    for inactive in [false, true] {
        let mut repository = MockUserRepository::new();

        repository.expect_get().once().return_once(move |_, _| {
            let mut user = user();
            user.status = UserStatus::Inactive;

            Ok(inactive.then_some(user))
        });

        let service = user_service(repository);

        let result = service
            .get_profile(&AuthenticatedPrincipal::session(
                Uuid::from_u128(1).into(),
                user().id,
                Uuid::nil(),
            ))
            .await;

        if inactive {
            assert!(matches!(result, Err(UserServiceError::InactiveUser)));
        } else {
            assert!(matches!(result, Err(UserServiceError::NotFound)));
        }
    }
}

#[tokio::test]
async fn repository_failures_propagate_without_a_profile() {
    let mut repository = MockUserRepository::new();

    repository.expect_get().once().return_once(|_, _| {
        Err(UserRepositoryError::EngineError(
            std::io::Error::other("database unavailable").into(),
        ))
    });

    let service = user_service(repository);

    assert!(matches!(
        service
            .get_profile(&AuthenticatedPrincipal::session(
                Uuid::from_u128(1).into(),
                user().id,
                Uuid::nil()
            ))
            .await,
        Err(UserServiceError::Internal(_))
    ));
}

#[tokio::test]
async fn personal_token_operations_require_active_human_session_and_role_scopes() {
    let tenant_id = TenantId::from(Uuid::from_u128(1));
    let mut repository = MockUserRepository::new();

    repository.expect_get().returning(|_, _| Ok(Some(user())));
    repository.expect_create_api_token().returning(|token| {
        assert_eq!(token.token_prefix, "cnp_mock_tok");
        assert_eq!(token.token_hash, vec![9, 8, 7]);

        Ok(token)
    });
    repository
        .expect_list_api_tokens()
        .returning(|_, _| Ok(vec![]));
    repository
        .expect_revoke_api_token()
        .returning(|_, _, _, _| Ok(true));

    let mut tokens = MockTokenFactory::new();

    tokens
        .expect_generate()
        .withf(|prefix| prefix == "cnp_")
        .times(1)
        .returning(|_| {
            (
                SecretToken::new("cnp_mock_token_secret"),
                PublicToken {
                    prefix: "cnp_mock_tok".into(),
                    hash: vec![9, 8, 7],
                },
            )
        });

    let service = user_service_with_tokens(repository, tokens);

    let oauth_principal = AuthenticatedPrincipal {
        tenant_id,
        user_id: user().id,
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
        Err(UserServiceError::SessionRequired)
    ));

    assert!(matches!(
        service.list_personal_tokens(&oauth_principal).await,
        Err(UserServiceError::SessionRequired)
    ));

    assert!(matches!(
        service
            .revoke_personal_token(&oauth_principal, Uuid::from_u128(1).into())
            .await,
        Err(UserServiceError::SessionRequired)
    ));

    let session = AuthenticatedPrincipal::session(tenant_id, user().id, Uuid::from_u128(9));

    let admin_request = CreateApiToken {
        name: "admin-pat".parse().unwrap(),
        scopes: BTreeSet::from([Scope::Api(ApiScope::AdminRead)]),
        expires_at: None,
    };

    assert!(matches!(
        service.create_personal_token(&session, admin_request).await,
        Err(UserServiceError::ForbiddenScope)
    ));

    let past_request = CreateApiToken {
        name: "expired".parse().unwrap(),
        scopes: BTreeSet::from([Scope::Api(ApiScope::Read)]),
        expires_at: Some(Utc::now() - Duration::minutes(1)),
    };

    assert!(matches!(
        service.create_personal_token(&session, past_request).await,
        Err(UserServiceError::InvalidExpiration)
    ));

    let issued = service
        .create_personal_token(&session, request)
        .await
        .unwrap();

    assert_eq!(issued.token.as_str(), "cnp_mock_token_secret");
    assert_eq!(issued.summary.token_prefix, "cnp_mock_tok");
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

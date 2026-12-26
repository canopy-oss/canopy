use std::sync::Arc;

use canopy_server_repositories::{
    passkey::{MockPasskeyRepository, PasskeySetupToken, PasskeySetupTokenId},
    tenant::{AuthConfig, MockTenantRepository, Tenant, TenantId},
    users::{HumanDetails, MockUserRepository, User, UserDetails, UserId, UserRole, UserStatus},
};
use chrono::{Duration, Utc};
use openidconnect::CsrfToken;
use uuid::Uuid;

use super::*;
use crate::authn::{MockSessionIssuer, oauth::PublicOrigin};

fn sample_tenant(id: TenantId, slug: &str, auth: AuthConfig) -> Tenant {
    Tenant {
        id,
        slug: slug.parse().unwrap(),
        auth,
        root_plugin_instance: Uuid::nil().into(),
    }
}

fn sample_owner(id: UserId) -> User {
    User {
        id,
        display_name: "Tom".into(),
        status: UserStatus::Active,
        role: UserRole::Owner,
        revision: 1,
        details: UserDetails::Human(HumanDetails {
            email: "tom@localhost".into(),
            email_verified: true,
        }),
        created_at: Utc::now(),
    }
}

fn build_service(
    passkeys: MockPasskeyRepository,
    tenants: MockTenantRepository,
    users: MockUserRepository,
    sessions: MockSessionIssuer,
    challenges: Arc<dyn PasskeyChallengeStore>,
) -> PasskeyService {
    let origin = PublicOrigin::parse("http://localhost:3000").unwrap();

    PasskeyService::new(
        origin,
        Arc::new(passkeys),
        Arc::new(tenants),
        Arc::new(users),
        Arc::new(sessions),
        challenges,
    )
    .unwrap()
}

#[tokio::test]
async fn create_setup_link_resolves_default_or_explicit_passkey_tenant_and_rejects_oidc() {
    let tenant_id = TenantId::from(Uuid::from_u128(1));
    let owner_id = UserId::from(Uuid::from_u128(2));
    let owner = sample_owner(owner_id);

    let mut tenants = MockTenantRepository::new();

    tenants
        .expect_get_by_slug()
        .withf(|slug| slug.as_ref() == "default")
        .once()
        .returning(move |_| {
            Ok(Some(sample_tenant(
                tenant_id,
                "default",
                AuthConfig::Passkey,
            )))
        });

    tenants
        .expect_get_by_slug()
        .withf(|slug| slug.as_ref() == "disabled")
        .once()
        .returning(move |_| {
            Ok(Some(sample_tenant(
                tenant_id,
                "disabled",
                AuthConfig::Disabled,
            )))
        });

    let mut users = MockUserRepository::new();

    users
        .expect_list()
        .once()
        .returning(move |_, _| Ok(vec![owner.clone()]));

    let mut passkeys = MockPasskeyRepository::new();

    passkeys
        .expect_delete_expired_setup_tokens()
        .once()
        .returning(|_| Ok(0));

    passkeys
        .expect_create_setup_token()
        .once()
        .returning(|new_token| {
            Ok(PasskeySetupToken {
                id: PasskeySetupTokenId::new(),
                tenant_id: new_token.tenant_id,
                user_id: new_token.user_id,
                token_hash: new_token.token_hash,
                expires_at: new_token.expires_at,
                consumed_at: None,
                created_at: Utc::now(),
            })
        });

    let service = build_service(
        passkeys,
        tenants,
        users,
        MockSessionIssuer::new(),
        Arc::new(MokaPasskeyChallengeStore::new()),
    );

    let link = service.create_setup_link_for_tenant(None).await.unwrap();

    assert_eq!(link.tenant_slug.as_ref(), "default");
    assert_eq!(link.display_name, "Tom");
    assert!(
        link.url
            .starts_with("http://localhost:3000/auth/passkey/setup?token=")
    );

    let disabled_slug: TenantSlug = "disabled".parse().unwrap();

    let unsupported = service
        .create_setup_link_for_tenant(Some(&disabled_slug))
        .await
        .unwrap_err();

    assert!(matches!(
        unsupported,
        PasskeyServiceError::UnsupportedAuthMode
    ));
}

#[tokio::test]
async fn start_registration_validates_setup_token_and_stores_in_memory_challenge() {
    let tenant_id = TenantId::from(Uuid::from_u128(10));
    let owner_id = UserId::from(Uuid::from_u128(20));
    let owner = sample_owner(owner_id);
    let raw_token = CsrfToken::new_random_len(32).secret().clone();
    let expected_hash = hash_setup_token(&raw_token);

    let mut passkeys = MockPasskeyRepository::new();

    passkeys
        .expect_get_setup_token_by_hash()
        .once()
        .withf(move |hash| hash == expected_hash.as_slice())
        .returning(move |hash| {
            Ok(Some(PasskeySetupToken {
                id: PasskeySetupTokenId::new(),
                tenant_id,
                user_id: owner_id,
                token_hash: hash.to_vec(),
                expires_at: Utc::now() + Duration::minutes(15),
                consumed_at: None,
                created_at: Utc::now(),
            }))
        });

    passkeys
        .expect_list_passkeys_for_user()
        .once()
        .returning(|_, _| Ok(vec![]));

    let mut tenants = MockTenantRepository::new();

    tenants.expect_get().once().returning(move |_| {
        Ok(Some(sample_tenant(
            tenant_id,
            "default",
            AuthConfig::Passkey,
        )))
    });

    let mut users = MockUserRepository::new();

    users
        .expect_get()
        .once()
        .returning(move |_, _| Ok(Some(owner.clone())));

    let challenges = Arc::new(MokaPasskeyChallengeStore::new());
    let service = build_service(
        passkeys,
        tenants,
        users,
        MockSessionIssuer::new(),
        challenges.clone(),
    );

    let started = service.start_registration(&raw_token).await.unwrap();

    assert!(
        challenges
            .take_registration(&started.challenge_id)
            .await
            .is_some()
    );
    assert!(
        challenges
            .take_registration(&started.challenge_id)
            .await
            .is_none()
    );
}

#[tokio::test]
async fn start_authentication_enforces_browser_binding_and_requires_registered_passkey() {
    let tenant_id = TenantId::from(Uuid::from_u128(11));
    let state = CsrfToken::new_random_len(32).secret().clone();
    let binding = CsrfToken::new_random_len(32).secret().clone();
    let wrong_binding = CsrfToken::new_random_len(32).secret().clone();

    let challenges = Arc::new(MokaPasskeyChallengeStore::new());

    challenges
        .insert_login_ticket(
            state.clone(),
            PasskeyLoginTicket {
                tenant_id,
                tenant_slug: "default".parse().unwrap(),
                browser_binding_hash: login::hash(&binding),
                return_path: "/t/default/".into(),
                oauth_transaction_id: None,
                expires_at: Utc::now() + Duration::minutes(5),
            },
        )
        .await;

    let mut passkeys = MockPasskeyRepository::new();

    passkeys
        .expect_list_passkeys_for_tenant()
        .once()
        .returning(|_| Ok(vec![]));

    let service = build_service(
        passkeys,
        MockTenantRepository::new(),
        MockUserRepository::new(),
        MockSessionIssuer::new(),
        challenges,
    );

    let bad_binding = service
        .start_authentication(&state, Some(&wrong_binding))
        .await
        .unwrap_err();

    assert!(matches!(bad_binding, PasskeyServiceError::InvalidChallenge));

    let missing_passkeys = service
        .start_authentication(&state, Some(&binding))
        .await
        .unwrap_err();

    assert!(matches!(
        missing_passkeys,
        PasskeyServiceError::SetupRequired
    ));
}

#[tokio::test]
async fn start_login_stores_ticket_and_sanitizes_return_path() {
    let tenant_id = TenantId::from(Uuid::from_u128(10));
    let slug: TenantSlug = "default".parse().unwrap();
    let challenges = Arc::new(MokaPasskeyChallengeStore::new());

    let service = build_service(
        MockPasskeyRepository::new(),
        MockTenantRepository::new(),
        MockUserRepository::new(),
        MockSessionIssuer::new(),
        challenges.clone(),
    );

    let login = service
        .start_login(
            tenant_id,
            slug,
            Some("https://evil.example/phish".into()),
            None,
        )
        .await
        .unwrap();

    assert_eq!(
        login.authorization_url.as_str(),
        format!(
            "http://localhost:3000/auth/passkey?state={}",
            login.state.secret()
        )
    );

    let stored = challenges
        .get_login_ticket(login.state.secret())
        .await
        .expect("ticket must be stored");

    assert_eq!(stored.tenant_id, tenant_id);
    assert_eq!(stored.tenant_slug.as_ref(), "default");
    assert_eq!(stored.return_path, "/t/default/");
}

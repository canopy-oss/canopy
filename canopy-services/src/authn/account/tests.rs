use std::sync::Arc;

use canopy_server_repositories::{
    tenant::{AuthConfig, MockTenantRepository, Tenant, TenantId, TenantOidcConfig},
    users::{MockUserRepository, Profile, User, UserId, UserRole, UserStatus},
};
use chrono::Utc;
use uuid::Uuid;

use super::{AccountVerifier, AccountVerifierError};

fn tenant(id: TenantId, auth: AuthConfig) -> Tenant {
    Tenant {
        id,
        slug: "acme".parse().unwrap(),
        root_plugin_instance: None,
        auth,
    }
}

fn enabled_auth() -> AuthConfig {
    AuthConfig::Oidc(TenantOidcConfig {
        issuer_url: "https://idp.example".into(),
        client_id: "canopy".into(),
        client_secret: "secret".into(),
        redirect_uri: "https://canopy.example/api/auth/callback".into(),
        max_age_seconds: None,
    })
}

fn user(id: UserId, status: UserStatus) -> User {
    let now = Utc::now();

    User {
        id,
        kind: canopy_server_repositories::users::UserKind::Human,
        status,
        role: UserRole::Member,
        revision: 1,
        profile: Profile {
            display_name: "Alice".into(),
            email: "alice@example.com".into(),
            email_verified: true,
            avatar_url: None,
        },
        description: None,
        created_by: None,
        created_at: now,
        profile_synced_at: now,
    }
}

#[tokio::test]
async fn accepts_active_user_in_enabled_tenant() {
    let tenant_id = TenantId::from(Uuid::new_v4());
    let user_id = UserId::from(Uuid::new_v4());

    let mut tenants = MockTenantRepository::new();
    let mut users = MockUserRepository::new();

    tenants
        .expect_get()
        .once()
        .returning(|id| Ok(Some(tenant(id, enabled_auth()))));

    users
        .expect_get()
        .once()
        .returning(|_, id| Ok(Some(user(id, UserStatus::Active))));

    let verifier = AccountVerifier::new(Arc::new(users), Arc::new(tenants));
    let account = verifier.verify(tenant_id, user_id).await.unwrap().unwrap();

    assert_eq!(account.tenant.id, tenant_id);
    assert_eq!(account.user.id, user_id);
}

#[tokio::test]
async fn rejects_missing_or_disabled_tenant_without_querying_users() {
    let tenant_id = TenantId::from(Uuid::new_v4());
    let user_id = UserId::from(Uuid::new_v4());

    for response in [None, Some(tenant(tenant_id, AuthConfig::Disabled))] {
        let mut tenants = MockTenantRepository::new();
        let users = MockUserRepository::new();

        tenants
            .expect_get()
            .once()
            .returning(move |_| Ok(response.clone()));

        let verifier = AccountVerifier::new(Arc::new(users), Arc::new(tenants));

        assert!(verifier.verify(tenant_id, user_id).await.unwrap().is_none());
    }
}

#[tokio::test]
async fn rejects_missing_or_inactive_user() {
    let tenant_id = TenantId::from(Uuid::new_v4());
    let user_id = UserId::from(Uuid::new_v4());

    for response in [None, Some(user(user_id, UserStatus::Inactive))] {
        let mut tenants = MockTenantRepository::new();
        let mut users = MockUserRepository::new();

        tenants
            .expect_get()
            .once()
            .returning(|id| Ok(Some(tenant(id, enabled_auth()))));

        users
            .expect_get()
            .once()
            .returning(move |_, _| Ok(response.clone()));

        let verifier = AccountVerifier::new(Arc::new(users), Arc::new(tenants));

        assert!(verifier.verify(tenant_id, user_id).await.unwrap().is_none());
    }
}

#[tokio::test]
async fn propagates_repository_errors() {
    let tenant_id = TenantId::from(Uuid::new_v4());
    let user_id = UserId::from(Uuid::new_v4());

    let mut tenants = MockTenantRepository::new();
    let users = MockUserRepository::new();

    tenants.expect_get().once().returning(|_| {
        Err(
            canopy_server_repositories::tenant::TenantRepositoryError::EngineError(
                anyhow::anyhow!("db down"),
            ),
        )
    });

    let verifier = AccountVerifier::new(Arc::new(users), Arc::new(tenants));

    assert!(matches!(
        verifier.verify(tenant_id, user_id).await,
        Err(AccountVerifierError::TenantRepository(_))
    ));

    let mut tenants = MockTenantRepository::new();
    let mut users = MockUserRepository::new();

    tenants
        .expect_get()
        .once()
        .returning(|id| Ok(Some(tenant(id, enabled_auth()))));

    users.expect_get().once().returning(|_, _| {
        Err(
            canopy_server_repositories::users::UserRepositoryError::EngineError(anyhow::anyhow!(
                "db down"
            )),
        )
    });

    let verifier = AccountVerifier::new(Arc::new(users), Arc::new(tenants));

    assert!(matches!(
        verifier.verify(tenant_id, user_id).await,
        Err(AccountVerifierError::UserRepository(_))
    ));
}

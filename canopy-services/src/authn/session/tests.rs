use canopy_server_repositories::{
    session::MockSessionRepository,
    tenant::{AuthConfig, MockTenantRepository, Tenant},
    users::{MockUserRepository, Profile, User, UserRole, UserStatus},
};

use crate::authn::test_support::{active_users, enabled_tenants};

use super::*;

#[tokio::test]
async fn rejects_expired_and_revoked_sessions() {
    for revoked in [true, false] {
        let mut repo = MockSessionRepository::new();

        repo.expect_find().once().returning(move |_| {
            let now = Utc::now();

            Ok(Some(Session {
                id: Uuid::new_v4(),
                tenant_id: Uuid::new_v4().into(),
                user_id: Uuid::new_v4().into(),
                token_hash: vec![],
                identity_provider_issuer: String::new(),
                authenticated_at: now,
                created_at: now,
                expires_at: if revoked {
                    now + Duration::hours(1)
                } else {
                    now
                },
                revoked_at: revoked.then_some(now),
            }))
        });

        let service = SessionService::new(
            Arc::new(repo),
            AccountVerifier::new(active_users(), enabled_tenants()),
            SessionConfig::default(),
        )
        .unwrap();

        assert!(matches!(
            service.verify(&"A".repeat(43)).await,
            Err(Error::InvalidSessionToken)
        ));
    }
}

#[tokio::test]
async fn rejects_inactive_users_and_disabled_tenants() {
    let now = Utc::now();

    let session = Session {
        id: Uuid::new_v4(),
        tenant_id: Uuid::new_v4().into(),
        user_id: Uuid::new_v4().into(),
        token_hash: vec![],
        identity_provider_issuer: String::new(),
        authenticated_at: now,
        created_at: now,
        expires_at: now + Duration::hours(1),
        revoked_at: None,
    };

    let mut repo = MockSessionRepository::new();
    let inactive_session = session.clone();
    repo.expect_find()
        .once()
        .returning(move |_| Ok(Some(inactive_session.clone())));

    let mut inactive_users = MockUserRepository::new();

    inactive_users.expect_get().once().returning(move |_, id| {
        Ok(Some(User {
            id,
            kind: canopy_server_repositories::users::UserKind::Human,
            status: UserStatus::Inactive,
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
        }))
    });

    let service = SessionService::new(
        Arc::new(repo),
        AccountVerifier::new(Arc::new(inactive_users), enabled_tenants()),
        SessionConfig::default(),
    )
    .unwrap();

    assert!(matches!(
        service.verify(&"A".repeat(43)).await,
        Err(Error::InvalidSessionToken)
    ));

    let mut repo = MockSessionRepository::new();
    repo.expect_find()
        .once()
        .returning(move |_| Ok(Some(session.clone())));

    let mut disabled_tenants = MockTenantRepository::new();

    disabled_tenants.expect_get().once().returning(|id| {
        Ok(Some(Tenant {
            id,
            slug: "acme".parse().unwrap(),
            root_plugin_instance: None,
            auth: AuthConfig::Disabled,
        }))
    });

    let service = SessionService::new(
        Arc::new(repo),
        AccountVerifier::new(active_users(), Arc::new(disabled_tenants)),
        SessionConfig::default(),
    )
    .unwrap();

    assert!(matches!(
        service.verify(&"A".repeat(43)).await,
        Err(Error::InvalidSessionToken)
    ));
}

#[tokio::test]
async fn secrets_are_random_and_only_hashes_are_persisted() {
    let sessions = crate::authn::test_support::session_tokens();
    let now = Utc::now();

    let (token, expiry) = sessions
        .issue(
            Uuid::new_v4().into(),
            Uuid::new_v4().into(),
            "issuer".into(),
            now,
        )
        .await
        .unwrap();

    let row = sessions.verify(&token).await.unwrap();

    assert_eq!(row.token_hash.len(), 32);
    assert_eq!(row.expires_at, expiry);
    assert!(sessions.verify(&"x".repeat(43)).await.is_err());
    assert!(sessions.verify("invalid").await.is_err());
}

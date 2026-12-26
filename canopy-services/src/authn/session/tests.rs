use canopy_server_repositories::{
    session::MockSessionRepository,
    tenant::{AuthConfig, MockTenantRepository, Tenant},
    users::{MockUserRepository, User, UserRole, UserStatus},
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
            display_name: "Alice".into(),
            status: UserStatus::Inactive,
            role: UserRole::Member,
            revision: 1,
            details: canopy_server_repositories::users::UserDetails::Human(
                canopy_server_repositories::users::HumanDetails {
                    email: "alice@example.com".into(),
                    email_verified: true,
                },
            ),
            created_at: now,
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
            root_plugin_instance: Uuid::nil().into(),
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
    assert!(row.expires_at <= expiry);
    assert!(sessions.verify(&"x".repeat(43)).await.is_err());
    assert!(sessions.verify("invalid").await.is_err());
}

#[tokio::test]
async fn verify_slides_idle_expiry_lazily_and_enforces_max_lifetime() {
    let now = Utc::now();
    let session_id = Uuid::new_v4();

    let mut repo = MockSessionRepository::new();

    repo.expect_find().once().returning(move |_| {
        Ok(Some(Session {
            id: session_id,
            tenant_id: Uuid::new_v4().into(),
            user_id: Uuid::new_v4().into(),
            token_hash: vec![],
            identity_provider_issuer: String::new(),
            authenticated_at: now - Duration::days(2),
            created_at: now - Duration::days(2),
            expires_at: now + Duration::days(5),
            revoked_at: None,
        }))
    });

    repo.expect_extend()
        .once()
        .withf(move |id, next_expiry| *id == session_id && *next_expiry > now + Duration::days(6))
        .returning(|_, _| Ok(()));

    let service = SessionService::new(
        Arc::new(repo),
        AccountVerifier::new(active_users(), enabled_tenants()),
        SessionConfig::default(),
    )
    .unwrap();

    let verified = service.verify(&"A".repeat(43)).await.unwrap();

    assert!(verified.expires_at > now + Duration::days(6));

    let mut expired_repo = MockSessionRepository::new();

    expired_repo.expect_find().once().returning(move |_| {
        Ok(Some(Session {
            id: Uuid::new_v4(),
            tenant_id: Uuid::new_v4().into(),
            user_id: Uuid::new_v4().into(),
            token_hash: vec![],
            identity_provider_issuer: String::new(),
            authenticated_at: now - Duration::days(31),
            created_at: now - Duration::days(31),
            expires_at: now + Duration::days(1),
            revoked_at: None,
        }))
    });

    let service = SessionService::new(
        Arc::new(expired_repo),
        AccountVerifier::new(active_users(), enabled_tenants()),
        SessionConfig::default(),
    )
    .unwrap();

    assert!(matches!(
        service.verify(&"A".repeat(43)).await,
        Err(Error::InvalidSessionToken)
    ));
}

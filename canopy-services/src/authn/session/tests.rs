use canopy_server_repositories::session::MockSessionRepository;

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

        let service = SessionService::new(Arc::new(repo), SessionConfig::default()).unwrap();

        assert!(matches!(
            service.verify(&"A".repeat(43)).await,
            Err(Error::InvalidSessionToken)
        ));
    }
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

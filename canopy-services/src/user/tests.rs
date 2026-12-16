use canopy_server_repositories::users::{MockUserRepository, Profile, User};
use chrono::Utc;
use mockall::predicate::eq;
use uuid::Uuid;

use super::*;

fn user() -> User {
    User {
        id: Uuid::from_u128(2).into(),
        kind: UserKind::Human,
        status: UserStatus::Active,
        role: UserRole::Member,
        revision: 7,
        profile: Profile {
            display_name: "Alice".into(),
            email: "alice@example.com".into(),
            email_verified: true,
            avatar_url: None,
        },
        description: None,
        created_by: None,
        created_at: Utc::now(),
        profile_synced_at: Utc::now(),
    }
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

    let service = UserService::new(Arc::new(repository));
    let profile = service
        .get_profile(&crate::authn::AuthenticatedPrincipal::session(
            tenant_id,
            user().id,
            uuid::Uuid::nil(),
        ))
        .await
        .unwrap();

    assert_eq!(
        profile,
        UserProfile {
            user_id: user().id,
            kind: UserKind::Human,
            role: user().role,
            display_name: "Alice".into(),
            email: Some("alice@example.com".into()),
            email_verified: true,
            avatar_url: None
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

        let service = UserService::new(Arc::new(repository));

        let result = service
            .get_profile(&crate::authn::AuthenticatedPrincipal::session(
                Uuid::from_u128(1).into(),
                user().id,
                uuid::Uuid::nil(),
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

    let service = UserService::new(Arc::new(repository));

    assert!(matches!(
        service
            .get_profile(&crate::authn::AuthenticatedPrincipal::session(
                Uuid::from_u128(1).into(),
                user().id,
                uuid::Uuid::nil()
            ))
            .await,
        Err(UserServiceError::Repository(_))
    ));
}

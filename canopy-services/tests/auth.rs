use std::{sync::Arc, time::Duration};

use canopy_server_repositories::{
    surreal_db::{Config, SurrealClientPool, user::SurrealUserRepository},
    tenant::TenantId,
    users::{OIDCInfo, Profile, User, UserRepository, UserRepositoryError, UserStatus},
};
use canopy_services::auth::{AuthService, AuthServiceError};
use surrealdb::{
    Surreal,
    engine::remote::ws::{Client, Ws},
    types::RecordId,
};
use testcontainers::{
    ContainerAsync, GenericImage, ImageExt, core::IntoContainerPort, runners::AsyncRunner,
};
use tokio::time::{sleep, timeout};
use uuid::Uuid;

struct Fixture {
    service: AuthService,
    repository: Arc<SurrealUserRepository>,
    db: Arc<Surreal<Client>>,
    tenant: TenantId,
    _container: ContainerAsync<GenericImage>,
}

impl Fixture {
    async fn new() -> Self {
        let container = GenericImage::new("surrealdb/surrealdb", "v3.2.4")
            .with_exposed_port(8000.tcp())
            .with_cmd([
                "start",
                "--bind",
                "0.0.0.0:8000",
                "--unauthenticated",
                "--no-banner",
                "memory",
            ])
            .start()
            .await
            .expect("start SurrealDB (requires Docker)");
        let address = format!(
            "{}:{}",
            container.get_host().await.unwrap(),
            container.get_host_port_ipv4(8000.tcp()).await.unwrap()
        );
        let db = timeout(Duration::from_secs(30), async {
            loop {
                if let Ok(db) = Surreal::new::<Ws>(&address).await {
                    break db;
                }
                sleep(Duration::from_millis(100)).await;
            }
        })
        .await
        .expect("SurrealDB RPC startup timed out");
        let pool = SurrealClientPool::new(
            db,
            Config {
                max_capacity: 100,
                idle_time: Duration::from_secs(60),
            },
        );
        let tenant = TenantId::from(Uuid::new_v4());
        let db = pool.client(&tenant.to_string(), "app").await.unwrap();
        db.query(include_str!(
            "../../canopy-server-repositories/src/surreal_db/init.surql"
        ))
        .await
        .unwrap()
        .check()
        .unwrap();
        let repository = Arc::new(SurrealUserRepository::new(pool));
        Self {
            service: AuthService::new(repository.clone()),
            repository,
            db,
            tenant,
            _container: container,
        }
    }

    async fn seed(&self, email: &str, oidc: OIDCInfo) -> User {
        let user = self
            .repository
            .create(self.tenant, profile(email))
            .await
            .unwrap();
        self.repository
            .create_identity(self.tenant, user.id, oidc)
            .await
            .unwrap();
        self.repository
            .get(self.tenant, user.id)
            .await
            .unwrap()
            .unwrap()
    }

    async fn counts(&self) -> (usize, usize) {
        let mut result = self
            .db
            .query("SELECT VALUE id FROM user; SELECT VALUE id FROM user_identity;")
            .await
            .unwrap()
            .check()
            .unwrap();
        let users: Vec<RecordId> = result.take(0).unwrap();
        let identities: Vec<RecordId> = result.take(1).unwrap();
        (users.len(), identities.len())
    }
}

fn identity(issuer: &str, subject: &str) -> OIDCInfo {
    OIDCInfo {
        issuer: issuer.into(),
        subject: subject.into(),
    }
}

fn profile(email: &str) -> Profile {
    Profile {
        display_name: "Alice".into(),
        email: email.into(),
        email_verified: true,
        avatar_url: Some("https://example.test/avatar".into()),
    }
}

#[tokio::test]
async fn provisioning_and_repeated_callbacks_return_the_same_user() {
    let f = Fixture::new().await;
    let oidc = identity("issuer", "subject");
    let first = f
        .service
        .get_or_create_user(f.tenant, oidc.clone(), profile("a@example.test"), true)
        .await
        .unwrap();
    assert_eq!(first.status, UserStatus::Active);
    assert_eq!(first.revision, 2);
    let mut incoming = profile("a@example.test");
    incoming.display_name = "Updated".into();
    incoming.avatar_url = None;
    let repeated = f
        .service
        .get_or_create_user(f.tenant, oidc, incoming, false)
        .await
        .unwrap();
    assert_eq!(first.id, repeated.id);
    assert_eq!(first.created_at, repeated.created_at);
    assert_eq!(repeated.profile.display_name, "Updated");
    assert_eq!(repeated.profile.avatar_url, first.profile.avatar_url);
    assert!(repeated.profile_synced_at > first.profile_synced_at);
    assert_eq!(f.counts().await, (1, 1));
}

#[tokio::test]
async fn a_new_issuer_links_automatically_even_when_provisioning_is_disabled() {
    let f = Fixture::new().await;
    let old = identity("old-issuer", "old-subject");
    let user = f.seed("Alice@example.test", old.clone()).await;
    let new = identity("new-issuer", "new-subject");
    for _ in 0..2 {
        let linked = f
            .service
            .get_or_create_user(f.tenant, new.clone(), profile("ALICE@example.test"), false)
            .await
            .unwrap();
        assert_eq!(linked.id, user.id);
        assert_eq!(linked.created_at, user.created_at);
    }
    assert_eq!(
        f.repository
            .find_by_identity(f.tenant, &old)
            .await
            .unwrap()
            .unwrap()
            .id,
        user.id
    );
    assert_eq!(f.counts().await, (1, 2));
}

#[tokio::test]
async fn a_different_subject_under_the_same_issuer_fails_without_provisioning() {
    let f = Fixture::new().await;
    let user = f.seed("a@example.test", identity("issuer", "first")).await;
    assert!(matches!(
        f.service
            .get_or_create_user(
                f.tenant,
                identity("issuer", "second"),
                profile("a@example.test"),
                true
            )
            .await,
        Err(AuthServiceError::Repository(
            UserRepositoryError::IdentityConflict
        ))
    ));
    assert_eq!(f.counts().await, (1, 1));
    assert_eq!(
        f.repository
            .get(f.tenant, user.id)
            .await
            .unwrap()
            .unwrap()
            .profile_synced_at,
        user.profile_synced_at
    );
}

#[tokio::test]
async fn inactive_users_cannot_login_or_acquire_a_new_identity() {
    let f = Fixture::new().await;
    let old = identity("old", "subject");
    let user = f.seed("a@example.test", old.clone()).await;
    let inactive = f
        .repository
        .update_status(f.tenant, user.id, UserStatus::Inactive)
        .await
        .unwrap();
    for oidc in [old, identity("new", "subject")] {
        assert!(matches!(
            f.service
                .get_or_create_user(f.tenant, oidc, profile("a@example.test"), true)
                .await,
            Err(AuthServiceError::InactiveUser)
        ));
    }
    let current = f.repository.get(f.tenant, user.id).await.unwrap().unwrap();
    assert_eq!(current.revision, inactive.revision);
    assert_eq!(current.profile_synced_at, user.profile_synced_at);
    assert_eq!(f.counts().await, (1, 1));
}

#[tokio::test]
async fn unknown_identities_require_an_explicitly_verified_email() {
    let f = Fixture::new().await;
    f.seed("existing@example.test", identity("old", "subject"))
        .await;
    for email in ["existing@example.test", "new@example.test"] {
        let mut incoming = profile(email);
        incoming.email_verified = false;
        assert!(matches!(
            f.service
                .get_or_create_user(f.tenant, identity("new", email), incoming, true)
                .await,
            Err(AuthServiceError::UnverifiedEmail)
        ));
    }
    assert_eq!(f.counts().await, (1, 1));
}

#[tokio::test]
async fn provisioning_policy_only_blocks_new_users() {
    let f = Fixture::new().await;
    assert!(matches!(
        f.service
            .get_or_create_user(
                f.tenant,
                identity("issuer", "subject"),
                profile("a@example.test"),
                false
            )
            .await,
        Err(AuthServiceError::ProvisioningDisabled)
    ));
    assert_eq!(f.counts().await, (0, 0));
}

#[tokio::test]
async fn known_identity_wins_over_an_email_collision_with_an_inactive_user() {
    let f = Fixture::new().await;
    let oidc = identity("issuer", "first");
    let mut original = profile("original@example.test");
    original.email_verified = false;
    let user = f
        .repository
        .create(f.tenant, original.clone())
        .await
        .unwrap();
    f.repository
        .create_identity(f.tenant, user.id, oidc.clone())
        .await
        .unwrap();
    let other = f
        .seed("occupied@example.test", identity("issuer", "second"))
        .await;
    let other = f
        .repository
        .update_status(f.tenant, other.id, UserStatus::Inactive)
        .await
        .unwrap();
    let mut incoming = profile("OCCUPIED@example.test");
    incoming.display_name = "Updated".into();
    let logged_in = f
        .service
        .get_or_create_user(f.tenant, oidc, incoming, false)
        .await
        .unwrap();
    assert_eq!(logged_in.id, user.id);
    assert_eq!(logged_in.profile.email, original.email);
    assert!(!logged_in.profile.email_verified);
    assert_eq!(logged_in.profile.display_name, "Updated");
    assert_eq!(
        f.repository
            .get(f.tenant, other.id)
            .await
            .unwrap()
            .unwrap()
            .revision,
        other.revision
    );
    assert_eq!(f.counts().await, (2, 2));
}

#[tokio::test]
async fn changing_email_preserves_the_user_and_its_historical_identity() {
    let f = Fixture::new().await;
    let oidc = identity("old", "subject");
    let user = f.seed("old@example.test", oidc.clone()).await;
    let changed = f
        .service
        .get_or_create_user(f.tenant, oidc.clone(), profile("new@example.test"), false)
        .await
        .unwrap();
    assert_eq!(changed.id, user.id);
    assert_eq!(changed.profile.email, "new@example.test");
    let migrated = f
        .service
        .get_or_create_user(
            f.tenant,
            identity("new", "subject"),
            profile("NEW@example.test"),
            false,
        )
        .await
        .unwrap();
    assert_eq!(migrated.id, user.id);
    assert_eq!(
        f.repository
            .find_by_identity(f.tenant, &oidc)
            .await
            .unwrap()
            .unwrap()
            .id,
        user.id
    );
    assert!(
        f.repository
            .find_by_email(f.tenant, "old@example.test")
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(f.counts().await, (1, 2));
}

#[tokio::test]
async fn failed_identity_creation_rolls_back_the_new_user() {
    let f = Fixture::new().await;
    f.db.query("DEFINE FIELD OVERWRITE subject ON user_identity TYPE string ASSERT $value != 'reject' READONLY;")
        .await.unwrap().check().unwrap();
    assert!(matches!(
        f.service
            .get_or_create_user(
                f.tenant,
                identity("issuer", "reject"),
                profile("a@example.test"),
                true
            )
            .await,
        Err(AuthServiceError::Repository(
            UserRepositoryError::EngineError(_)
        ))
    ));
    assert_eq!(f.counts().await, (0, 0));
}

#[tokio::test]
async fn failed_profile_sync_rolls_back_the_new_identity() {
    let f = Fixture::new().await;
    let user = f.seed("a@example.test", identity("old", "subject")).await;
    f.db.query(
        "DEFINE FIELD OVERWRITE display_name ON user TYPE string ASSERT $value != 'reject';",
    )
    .await
    .unwrap()
    .check()
    .unwrap();
    let mut incoming = profile("a@example.test");
    incoming.display_name = "reject".into();
    assert!(matches!(
        f.service
            .get_or_create_user(f.tenant, identity("new", "subject"), incoming, true)
            .await,
        Err(AuthServiceError::Repository(
            UserRepositoryError::EngineError(_)
        ))
    ));
    assert_eq!(f.counts().await, (1, 1));
    assert_eq!(
        f.repository
            .get(f.tenant, user.id)
            .await
            .unwrap()
            .unwrap()
            .revision,
        user.revision
    );
}

#[tokio::test]
async fn concurrent_callbacks_converge_after_retrying_a_storage_conflict() {
    let f = Fixture::new().await;
    let oidc = identity("issuer", "subject");
    let (first, second) = tokio::join!(
        f.service
            .get_or_create_user(f.tenant, oidc.clone(), profile("a@example.test"), true),
        f.service
            .get_or_create_user(f.tenant, oidc.clone(), profile("a@example.test"), true),
    );
    let mut users = Vec::new();
    for result in [first, second] {
        match result {
            Ok(user) => users.push(user),
            Err(AuthServiceError::Repository(
                UserRepositoryError::TransactionConflict | UserRepositoryError::EmailConflict,
            )) => {
                users.push(
                    f.service
                        .get_or_create_user(f.tenant, oidc.clone(), profile("a@example.test"), true)
                        .await
                        .unwrap(),
                );
            }
            Err(error) => panic!("unexpected login error: {error:?}"),
        }
    }
    assert_eq!(users[0].id, users[1].id);
    assert_eq!(f.counts().await, (1, 1));
}

#[tokio::test]
async fn migration_cannot_link_two_new_subjects_sharing_an_email() {
    let f = Fixture::new().await;
    let original = f.seed("a@example.test", identity("old", "original")).await;
    let identities = [identity("new", "first"), identity("new", "second")];
    let (first, second) = tokio::join!(
        f.service.get_or_create_user(
            f.tenant,
            identities[0].clone(),
            profile("a@example.test"),
            true
        ),
        f.service.get_or_create_user(
            f.tenant,
            identities[1].clone(),
            profile("a@example.test"),
            true
        ),
    );
    let mut successes = 0;
    for (result, identity) in [first, second].into_iter().zip(identities) {
        match result {
            Ok(user) => {
                successes += 1;
                assert_eq!(user.id, original.id);
            }
            Err(AuthServiceError::Repository(
                UserRepositoryError::TransactionConflict | UserRepositoryError::IdentityConflict,
            )) => {
                assert!(matches!(
                    f.service
                        .get_or_create_user(f.tenant, identity, profile("a@example.test"), true)
                        .await,
                    Err(AuthServiceError::Repository(
                        UserRepositoryError::IdentityConflict
                    ))
                ));
            }
            Err(error) => panic!("unexpected migration error: {error:?}"),
        }
    }
    assert_eq!(successes, 1);
    assert_eq!(f.counts().await, (1, 2));
}

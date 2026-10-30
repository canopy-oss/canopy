use std::{sync::Arc, time::Duration};

use canopy_server_repositories::{
    surreal_db::{
        Config, SurrealClientPool,
        user::{SurrealUser, SurrealUserRepository},
    },
    tenant::TenantId,
    users::{
        OIDCInfo, Profile, TransactionalUserRepository, UserId, UserRepository,
        UserRepositoryError, UserStatus,
    },
};
use surrealdb::{
    Surreal,
    engine::remote::ws::{Client, Ws},
    types::{RecordId, SurrealValue},
};
use testcontainers::{
    ContainerAsync, GenericImage, ImageExt, core::IntoContainerPort, runners::AsyncRunner,
};
use tokio::time::{sleep, timeout};
use uuid::Uuid;

type RemoteDb = Surreal<Client>;

async fn fixture() -> (
    SurrealUserRepository,
    Arc<RemoteDb>,
    TenantId,
    TenantId,
    ContainerAsync<GenericImage>,
) {
    let tenant_id = TenantId::from(Uuid::new_v4());
    let other_tenant_id = TenantId::from(Uuid::new_v4());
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
        .expect("start SurrealDB container (requires a running Docker daemon)");

    let host = container.get_host().await.unwrap();
    let port = container.get_host_port_ipv4(8000.tcp()).await.unwrap();
    let address = format!("{host}:{port}");

    // A successful WebSocket connection verifies RPC readiness, not just that
    // the container has started or its port has been assigned.
    let db: RemoteDb = timeout(Duration::from_secs(30), async {
        loop {
            if let Ok(db) = Surreal::new::<Ws>(&address).await {
                break db;
            }

            sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("SurrealDB RPC startup timed out");

    let client = SurrealClientPool::new(
        db,
        Config {
            max_capacity: 100,
            idle_time: Duration::from_secs(60),
        },
    );
    for tenant_id in [tenant_id, other_tenant_id] {
        client
            .client(&tenant_id.to_string(), "app")
            .await
            .unwrap()
            .query(include_str!("../src/surreal_db/init.surql"))
            .await
            .unwrap()
            .check()
            .expect("initialize tenant schema");
    }
    let db = client.client(&tenant_id.to_string(), "app").await.unwrap();

    // The repository keeps one handle; the raw handle lets tests perform
    // writes the trait does not express.
    let repo = SurrealUserRepository::new(client);

    (repo, db, tenant_id, other_tenant_id, container)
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
        email_verified: false,
        avatar_url: Some("https://example.test/avatar".into()),
    }
}

fn assert_transaction_conflict(result: Result<(), UserRepositoryError>) {
    assert!(matches!(
        result,
        Err(UserRepositoryError::TransactionConflict)
    ));
}

async fn counts(db: &RemoteDb) -> (usize, usize) {
    let mut response = db
        .query("SELECT VALUE id FROM user; SELECT VALUE id FROM user_identity;")
        .await
        .unwrap()
        .check()
        .unwrap();
    let users: Vec<RecordId> = response.take(0).unwrap();
    let identities: Vec<RecordId> = response.take(1).unwrap();
    (users.len(), identities.len())
}

/// The exact same persistence contract runs against both execution paths.
async fn crud_contract<R: UserRepository + ?Sized>(repo: &R, tenant: TenantId) {
    assert!(
        repo.get(tenant, UserId::from(Uuid::new_v4()))
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        repo.find_by_identity(tenant, &identity("issuer", "missing"))
            .await
            .unwrap()
            .is_none()
    );
    let first = repo
        .create(tenant, profile("shared@example.test"))
        .await
        .unwrap();
    let second = repo
        .create(tenant, profile("second@example.test"))
        .await
        .unwrap();
    assert_ne!(first.id, second.id);
    assert_eq!(first.status, UserStatus::Active);
    assert_eq!(first.revision, 1);
    assert_eq!(second.status, UserStatus::Active);
    assert_eq!(
        repo.get(tenant, first.id).await.unwrap().unwrap().profile,
        first.profile
    );
    // Lookup includes unverified cached addresses and uses the database's case folding.
    assert_eq!(
        repo.find_by_email(tenant, "SHARED@example.test")
            .await
            .unwrap()
            .unwrap()
            .id,
        first.id
    );

    let external = identity("https://issuer.example/", "CaseSensitive");
    let mapping = repo
        .create_identity(tenant, first.id, external.clone())
        .await
        .unwrap();
    let after_identity_creation = repo.get(tenant, first.id).await.unwrap().unwrap();
    assert_eq!(after_identity_creation.revision, first.revision + 1);
    assert_eq!(
        after_identity_creation.profile_synced_at,
        first.profile_synced_at
    );
    assert_eq!(mapping.user, first.id);
    assert_eq!(mapping.oidc, external);
    assert_eq!(
        repo.find_by_identity(tenant, &external)
            .await
            .unwrap()
            .unwrap()
            .id,
        first.id
    );
    assert!(
        repo.find_by_identity(tenant, &identity("https://issuer.example", "CaseSensitive"))
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        repo.find_by_identity(
            tenant,
            &identity("https://issuer.example/", "casesensitive")
        )
        .await
        .unwrap()
        .is_none()
    );
    repo.create_identity(tenant, first.id, identity("another", "subject"))
        .await
        .unwrap();

    let before_status = repo.get(tenant, first.id).await.unwrap().unwrap();
    let inactive = repo
        .update_status(tenant, first.id, UserStatus::Inactive)
        .await
        .unwrap();
    assert_eq!(inactive.id, first.id);
    assert_eq!(inactive.status, UserStatus::Inactive);
    assert_eq!(inactive.revision, before_status.revision + 1);
    assert_eq!(inactive.profile, first.profile);
    assert_eq!(inactive.created_at, first.created_at);
    assert_eq!(inactive.profile_synced_at, first.profile_synced_at);
    assert_eq!(
        repo.get(tenant, first.id).await.unwrap().unwrap().status,
        UserStatus::Inactive
    );
    assert_eq!(
        repo.find_by_identity(tenant, &external)
            .await
            .unwrap()
            .unwrap()
            .status,
        UserStatus::Inactive
    );
    // The repository returns inactive users too; eligibility is a service policy.
    let matched = repo
        .find_by_email(tenant, "shared@example.test")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(matched.id, first.id);
    assert_eq!(matched.status, UserStatus::Inactive);

    let mut changed = first.profile.clone();
    changed.display_name = "Updated".into();
    changed.email = "updated@example.test".into();
    changed.email_verified = true;
    changed.avatar_url = None;
    let updated = repo
        .update_profile(tenant, first.id, changed.clone())
        .await
        .unwrap();
    assert_eq!(updated.profile, changed);
    assert_eq!(updated.status, UserStatus::Inactive);
    assert_eq!(updated.revision, inactive.revision + 1);
    assert_eq!(updated.created_at, first.created_at);
    assert_eq!(
        repo.find_by_identity(tenant, &external)
            .await
            .unwrap()
            .unwrap()
            .id,
        first.id
    );
    assert_eq!(
        repo.find_by_identity(tenant, &identity("another", "subject"))
            .await
            .unwrap()
            .unwrap()
            .id,
        first.id
    );
    assert!(updated.profile_synced_at > first.profile_synced_at);
    assert!(
        repo.find_by_email(tenant, "shared@example.test")
            .await
            .unwrap()
            .is_none()
    );

    let active = repo
        .update_status(tenant, first.id, UserStatus::Active)
        .await
        .unwrap();
    assert_eq!(active.status, UserStatus::Active);
    assert_eq!(active.revision, updated.revision + 1);
    assert_eq!(active.profile, updated.profile);
    assert_eq!(active.profile_synced_at, updated.profile_synced_at);
    assert_eq!(active.created_at, first.created_at);

    assert_eq!(
        repo.delete(tenant, first.id).await.unwrap().unwrap().id,
        first.id
    );
    assert!(repo.delete(tenant, first.id).await.unwrap().is_none());
    assert!(
        repo.find_by_identity(tenant, &external)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        repo.find_by_identity(tenant, &identity("another", "subject"))
            .await
            .unwrap()
            .is_none()
    );
    assert!(repo.get(tenant, second.id).await.unwrap().is_some());
}

#[tokio::test]
async fn regular_repository_crud() {
    let (repo, db, tenant, _, _container) = fixture().await;
    crud_contract(&repo, tenant).await;
    assert_eq!(counts(&db).await, (1, 0));
    assert!(matches!(
        repo.update_profile(
            tenant,
            UserId::from(Uuid::new_v4()),
            profile("missing@example.test")
        )
        .await,
        Err(UserRepositoryError::NotFound)
    ));
    assert!(matches!(
        repo.update_status(tenant, UserId::from(Uuid::new_v4()), UserStatus::Inactive)
            .await,
        Err(UserRepositoryError::NotFound)
    ));
}

#[tokio::test]
async fn transaction_reuses_crud_and_commits_all_writes() {
    let (repo, db, tenant, _, _container) = fixture().await;
    let tx = repo.begin_transaction(tenant).await.unwrap();
    crud_contract(tx.as_ref(), tenant).await;
    let user = tx.create(tenant, profile("a@example.test")).await.unwrap();
    let mapping = tx
        .create_identity(tenant, user.id, identity("issuer", "subject"))
        .await
        .unwrap();
    assert_eq!(tx.get(tenant, user.id).await.unwrap().unwrap().id, user.id);
    assert!(
        tx.find_by_email(tenant, "a@example.test")
            .await
            .unwrap()
            .is_some()
    );
    assert_eq!(
        tx.find_by_identity(tenant, &mapping.oidc)
            .await
            .unwrap()
            .unwrap()
            .id,
        user.id
    );
    let mut changed = user.profile;
    changed.avatar_url = None;
    changed.display_name = "Updated".into();
    assert_eq!(
        tx.update_profile(tenant, user.id, changed.clone())
            .await
            .unwrap()
            .profile,
        changed
    );
    let temporary = tx
        .create(tenant, profile("temporary@example.test"))
        .await
        .unwrap();
    tx.create_identity(tenant, temporary.id, identity("issuer", "temporary"))
        .await
        .unwrap();
    tx.delete(tenant, temporary.id).await.unwrap();
    assert!(tx.get(tenant, temporary.id).await.unwrap().is_none());
    assert_eq!(counts(&db).await, (0, 0));
    tx.commit().await.unwrap();
    assert_eq!(counts(&db).await, (2, 1));
    assert_eq!(
        repo.get(tenant, user.id).await.unwrap().unwrap().profile,
        changed
    );
}

#[tokio::test]
async fn cancel_rolls_back_creates_updates_and_deletes() {
    let (repo, db, tenant, _, _container) = fixture().await;
    let original = repo
        .create(tenant, profile("original@example.test"))
        .await
        .unwrap();
    repo.create_identity(tenant, original.id, identity("issuer", "original"))
        .await
        .unwrap();
    let tx = repo.begin_transaction(tenant).await.unwrap();
    let mut changed = original.profile.clone();
    changed.display_name = "Transient".into();
    tx.update_profile(tenant, original.id, changed)
        .await
        .unwrap();
    assert_eq!(
        tx.update_status(tenant, original.id, UserStatus::Inactive)
            .await
            .unwrap()
            .status,
        UserStatus::Inactive
    );
    assert_eq!(
        repo.get(tenant, original.id).await.unwrap().unwrap().status,
        UserStatus::Active
    );
    tx.delete(tenant, original.id).await.unwrap();
    assert!(
        tx.find_by_identity(tenant, &identity("issuer", "original"))
            .await
            .unwrap()
            .is_none()
    );
    let transient = tx
        .create(tenant, profile("transient@example.test"))
        .await
        .unwrap();
    tx.create_identity(tenant, transient.id, identity("issuer", "transient"))
        .await
        .unwrap();
    assert!(tx.get(tenant, original.id).await.unwrap().is_none());
    tx.cancel().await.unwrap();
    assert_eq!(counts(&db).await, (1, 1));
    let current = repo.get(tenant, original.id).await.unwrap().unwrap();
    assert_eq!(current.profile, original.profile);
    assert_eq!(current.status, original.status);
    assert_eq!(current.profile_synced_at, original.profile_synced_at);
    assert_eq!(
        repo.find_by_identity(tenant, &identity("issuer", "original"))
            .await
            .unwrap()
            .unwrap()
            .id,
        original.id
    );
    assert!(repo.get(tenant, transient.id).await.unwrap().is_none());
}

#[tokio::test]
async fn identity_write_failure_can_be_cancelled_without_orphans() {
    let (repo, db, tenant, _, _container) = fixture().await;
    db.query("DEFINE FIELD OVERWRITE subject ON user_identity TYPE string ASSERT $value != 'reject' READONLY;")
        .await.unwrap().check().unwrap();
    let tx = repo.begin_transaction(tenant).await.unwrap();
    let user = tx.create(tenant, profile("a@example.test")).await.unwrap();
    assert!(
        tx.create_identity(tenant, user.id, identity("issuer", "reject"))
            .await
            .is_err()
    );
    tx.cancel().await.unwrap();
    assert_eq!(counts(&db).await, (0, 0));
}

#[tokio::test]
async fn identity_constraint_failures_cancel_all_pending_writes() {
    let (repo, db, tenant, _, _container) = fixture().await;
    let user = repo
        .create(tenant, profile("existing@example.test"))
        .await
        .unwrap();
    let oidc = identity("issuer", "original");
    repo.create_identity(tenant, user.id, oidc.clone())
        .await
        .unwrap();
    let before = repo.get(tenant, user.id).await.unwrap().unwrap();
    let missing = UserId::from(Uuid::new_v4());
    for (owner, oidc) in [
        (user.id, oidc.clone()),
        (user.id, identity("issuer", "different")),
        (missing, identity("issuer", "missing")),
    ] {
        let tx = repo.begin_transaction(tenant).await.unwrap();
        let pending = tx
            .create(tenant, profile("pending@example.test"))
            .await
            .unwrap();
        let error = tx.create_identity(tenant, owner, oidc).await.unwrap_err();
        if owner == missing {
            assert!(matches!(error, UserRepositoryError::NotFound));
        } else {
            assert!(matches!(error, UserRepositoryError::IdentityConflict));
        }
        tx.cancel().await.unwrap();
        assert_eq!(counts(&db).await, (1, 1));
        assert!(repo.get(tenant, pending.id).await.unwrap().is_none());
        assert_eq!(
            repo.get(tenant, user.id).await.unwrap().unwrap().revision,
            before.revision
        );
    }
}

#[tokio::test]
async fn identity_creation_conflicts_with_concurrent_owner_deletion() {
    let (repo, db, tenant, _, _container) = fixture().await;
    let user = repo
        .create(tenant, profile("a@example.test"))
        .await
        .unwrap();
    let tx = repo.begin_transaction(tenant).await.unwrap();
    tx.create_identity(tenant, user.id, identity("issuer", "subject"))
        .await
        .unwrap();
    repo.delete(tenant, user.id).await.unwrap();
    assert_transaction_conflict(tx.commit().await);
    assert_eq!(counts(&db).await, (0, 0));
}

#[tokio::test]
async fn user_deletion_conflicts_with_concurrent_identity_creation() {
    let (repo, db, tenant, _, _container) = fixture().await;
    let user = repo
        .create(tenant, profile("a@example.test"))
        .await
        .unwrap();
    let original = identity("old-issuer", "original");
    repo.create_identity(tenant, user.id, original.clone())
        .await
        .unwrap();
    let tx = repo.begin_transaction(tenant).await.unwrap();
    tx.delete(tenant, user.id).await.unwrap();
    let new = identity("new-issuer", "new");
    repo.create_identity(tenant, user.id, new.clone())
        .await
        .unwrap();
    assert_transaction_conflict(tx.commit().await);
    assert_eq!(counts(&db).await, (1, 2));
    for oidc in [&original, &new] {
        assert_eq!(
            repo.find_by_identity(tenant, oidc)
                .await
                .unwrap()
                .unwrap()
                .id,
            user.id
        );
    }
    repo.delete(tenant, user.id).await.unwrap();
    assert_eq!(counts(&db).await, (0, 0));
}

#[tokio::test]
async fn identity_uniqueness_reassignment_and_referential_checks() {
    let (repo, db, tenant, _, _container) = fixture().await;
    let first = repo
        .create(tenant, profile("a@example.test"))
        .await
        .unwrap();
    let second = repo
        .create(tenant, profile("b@example.test"))
        .await
        .unwrap();
    let external = identity("issuer", "subject");
    repo.create_identity(tenant, first.id, external.clone())
        .await
        .unwrap();
    let before_duplicate = repo.get(tenant, first.id).await.unwrap().unwrap();
    assert!(matches!(
        repo.create_identity(tenant, first.id, external.clone())
            .await,
        Err(UserRepositoryError::IdentityConflict)
    ));
    assert_eq!(
        repo.get(tenant, first.id).await.unwrap().unwrap().revision,
        before_duplicate.revision
    );
    assert!(matches!(
        repo.create_identity(tenant, second.id, external.clone())
            .await,
        Err(UserRepositoryError::IdentityConflict)
    ));
    assert!(matches!(
        repo.create_identity(tenant, first.id, identity("issuer", "different-subject"))
            .await,
        Err(UserRepositoryError::IdentityConflict)
    ));
    let error = db.query("CREATE user_identity SET user = $user, issuer = 'issuer', subject = 'different-subject'")
        .bind(("user", RecordId::from(first.id)))
        .await.unwrap().check().unwrap_err();
    assert!(matches!(
        UserRepositoryError::from(error),
        UserRepositoryError::IdentityConflict
    ));
    assert!(matches!(
        repo.create_identity(
            tenant,
            UserId::from(Uuid::new_v4()),
            identity("issuer", "missing")
        )
        .await,
        Err(UserRepositoryError::NotFound)
    ));
    let record = RecordId::from(first.id);
    assert!(
        db.query("CREATE user_identity SET user = $user, issuer = 'issuer', subject = 'subject'")
            .bind(("user", record))
            .await
            .unwrap()
            .check()
            .is_err()
    );
    assert!(
        db.query("UPDATE user_identity SET subject = 'changed'")
            .await
            .unwrap()
            .check()
            .is_err()
    );
    assert_eq!(
        repo.find_by_identity(tenant, &external)
            .await
            .unwrap()
            .unwrap()
            .id,
        first.id
    );
    let historical = identity("historical-issuer", "historical-subject");
    repo.create_identity(tenant, first.id, historical.clone())
        .await
        .unwrap();
    let other = identity("issuer", "second-user");
    repo.create_identity(tenant, second.id, other.clone())
        .await
        .unwrap();
    assert_eq!(counts(&db).await, (2, 3));
    let _: Option<SurrealUser> = db.delete(RecordId::from(first.id)).await.unwrap();
    assert!(
        repo.find_by_identity(tenant, &external)
            .await
            .unwrap()
            .is_none()
    );
    // Explicit user deletion cascades to mappings, including writes outside the repository.
    assert_eq!(counts(&db).await, (1, 1));
    assert!(
        repo.find_by_identity(tenant, &historical)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        repo.find_by_identity(tenant, &other)
            .await
            .unwrap()
            .unwrap()
            .id,
        second.id
    );
    // Ownership validation applies to writes outside the repository too.
    let error = db
        .query("CREATE $record SET user = $user, issuer = $issuer, subject = $subject")
        .bind((
            "record",
            RecordId::new(
                "user_identity",
                surrealdb::types::Uuid::from(Uuid::new_v4()),
            ),
        ))
        .bind(("user", RecordId::from(first.id)))
        .bind(("issuer", external.issuer.clone()))
        .bind(("subject", external.subject.clone()))
        .await
        .unwrap()
        .check()
        .unwrap_err();
    assert!(matches!(
        UserRepositoryError::from(error),
        UserRepositoryError::NotFound
    ));
    assert_eq!(counts(&db).await, (1, 1));
    assert!(
        repo.find_by_identity(tenant, &external)
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn tenant_isolation_and_transaction_scope() {
    let (repo, db, tenant, other_tenant, _container) = fixture().await;
    let first = repo
        .create(tenant, profile("same@example.test"))
        .await
        .unwrap();
    let other = repo
        .create(other_tenant, profile("same@example.test"))
        .await
        .unwrap();
    repo.create_identity(tenant, first.id, identity("issuer", "subject"))
        .await
        .unwrap();
    repo.create_identity(other_tenant, other.id, identity("issuer", "subject"))
        .await
        .unwrap();
    assert!(repo.get(other_tenant, first.id).await.unwrap().is_none());
    assert_eq!(
        repo.find_by_identity(other_tenant, &identity("issuer", "subject"))
            .await
            .unwrap()
            .unwrap()
            .id,
        other.id
    );
    let tx = repo.begin_transaction(tenant).await.unwrap();
    assert!(
        tx.create(other_tenant, profile("wrong@example.test"))
            .await
            .is_err()
    );
    assert!(tx.get(other_tenant, other.id).await.is_err());
    assert!(
        tx.find_by_email(other_tenant, "same@example.test")
            .await
            .is_err()
    );
    assert!(
        tx.find_by_identity(other_tenant, &identity("issuer", "subject"))
            .await
            .is_err()
    );
    assert!(
        tx.create_identity(other_tenant, other.id, identity("issuer", "wrong"))
            .await
            .is_err()
    );
    assert!(
        tx.update_profile(other_tenant, other.id, other.profile.clone())
            .await
            .is_err()
    );
    assert!(
        tx.update_status(other_tenant, other.id, UserStatus::Inactive)
            .await
            .is_err()
    );
    assert!(tx.delete(other_tenant, other.id).await.is_err());
    tx.find_by_email(tenant, "same@example.test").await.unwrap();
    // A different tenant already owns this address independently.
    assert_eq!(
        repo.find_by_email(other_tenant, "SAME@example.test")
            .await
            .unwrap()
            .unwrap()
            .id,
        other.id
    );
    tx.commit().await.unwrap();
    assert_eq!(counts(&db).await, (1, 1));
    assert!(repo.get(other_tenant, other.id).await.unwrap().is_some());
}

#[tokio::test]
async fn unrelated_transactions_commit_independently() {
    let (repo, db, tenant, _, _container) = fixture().await;
    let first = repo.begin_transaction(tenant).await.unwrap();
    let second = repo.begin_transaction(tenant).await.unwrap();
    assert!(
        first
            .find_by_email(tenant, "first@example.test")
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        second
            .find_by_email(tenant, "second@example.test")
            .await
            .unwrap()
            .is_none()
    );
    let first_user = first
        .create(tenant, profile("first@example.test"))
        .await
        .unwrap();
    first
        .create_identity(tenant, first_user.id, identity("issuer", "first"))
        .await
        .unwrap();
    let second_user = second
        .create(tenant, profile("second@example.test"))
        .await
        .unwrap();
    second
        .create_identity(tenant, second_user.id, identity("issuer", "second"))
        .await
        .unwrap();
    first.commit().await.unwrap();
    second.commit().await.unwrap();
    assert_eq!(counts(&db).await, (2, 2));
}

#[tokio::test]
async fn email_lookup_does_not_block_an_independent_insert() {
    let (repo, db, tenant, _, _container) = fixture().await;
    let tx = repo.begin_transaction(tenant).await.unwrap();
    assert!(
        tx.find_by_email(tenant, "same@example.test")
            .await
            .unwrap()
            .is_none()
    );
    let pending = tx
        .create(tenant, profile("unrelated@example.test"))
        .await
        .unwrap();
    let committed = repo
        .create(tenant, profile("same@example.test"))
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(counts(&db).await, (2, 0));
    assert!(repo.get(tenant, pending.id).await.unwrap().is_some());
    assert!(repo.get(tenant, committed.id).await.unwrap().is_some());
}

#[tokio::test]
async fn concurrent_same_email_creates_cannot_both_commit() {
    let (repo, db, tenant, _, _container) = fixture().await;
    let first = repo.begin_transaction(tenant).await.unwrap();
    let second = repo.begin_transaction(tenant).await.unwrap();
    for tx in [&first, &second] {
        assert!(
            tx.find_by_email(tenant, "same@example.test")
                .await
                .unwrap()
                .is_none()
        );
    }
    let first_user = first
        .create(tenant, profile("same@example.test"))
        .await
        .unwrap();
    let second_user = second
        .create(tenant, profile("same@example.test"))
        .await
        .unwrap();
    first
        .create_identity(tenant, first_user.id, identity("issuer", "first"))
        .await
        .unwrap();
    second
        .create_identity(tenant, second_user.id, identity("issuer", "second"))
        .await
        .unwrap();
    first.commit().await.unwrap();
    assert_transaction_conflict(second.commit().await);
    assert_eq!(counts(&db).await, (1, 1));
    assert_eq!(
        repo.find_by_identity(tenant, &identity("issuer", "first"))
            .await
            .unwrap()
            .unwrap()
            .id,
        first_user.id
    );
    assert!(
        repo.find_by_identity(tenant, &identity("issuer", "second"))
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn selected_user_write_conflicts_with_concurrent_identity_creation() {
    let (repo, db, tenant, _, _container) = fixture().await;
    let user = repo
        .create(tenant, profile("same@example.test"))
        .await
        .unwrap();
    let reader = repo.begin_transaction(tenant).await.unwrap();

    // Synchronizing the selected user turns its snapshot-dependent decision into a write.
    reader
        .update_profile(tenant, user.id, user.profile.clone())
        .await
        .unwrap();
    repo.create_identity(tenant, user.id, identity("issuer", "subject"))
        .await
        .unwrap();
    assert_transaction_conflict(reader.commit().await);
    assert_eq!(counts(&db).await, (1, 1));
}

#[tokio::test]
async fn competing_identity_creates_for_same_user_conflict() {
    let (repo, db, tenant, _, _container) = fixture().await;
    let user = repo
        .create(tenant, profile("same@example.test"))
        .await
        .unwrap();
    let first = repo.begin_transaction(tenant).await.unwrap();
    let second = repo.begin_transaction(tenant).await.unwrap();

    first
        .create_identity(tenant, user.id, identity("issuer", "first"))
        .await
        .unwrap();
    second
        .create_identity(tenant, user.id, identity("issuer", "second"))
        .await
        .unwrap();
    first.commit().await.unwrap();
    assert_transaction_conflict(second.commit().await);
    assert_eq!(counts(&db).await, (1, 1));
}

#[tokio::test]
async fn email_lookups_remain_snapshots_during_concurrent_changes() {
    let (repo, _, tenant, _, _container) = fixture().await;
    let user = repo
        .create(tenant, profile("old@example.test"))
        .await
        .unwrap();
    let tx = repo.begin_transaction(tenant).await.unwrap();
    assert!(
        tx.find_by_email(tenant, "old@example.test")
            .await
            .unwrap()
            .is_some()
    );
    assert!(
        tx.find_by_email(tenant, "new@example.test")
            .await
            .unwrap()
            .is_none()
    );
    repo.update_profile(tenant, user.id, profile("new@example.test"))
        .await
        .unwrap();
    assert!(
        tx.find_by_email(tenant, "old@example.test")
            .await
            .unwrap()
            .is_some()
    );
    assert!(
        tx.find_by_email(tenant, "new@example.test")
            .await
            .unwrap()
            .is_none()
    );
    tx.commit().await.unwrap();
    assert!(
        repo.find_by_email(tenant, "old@example.test")
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        repo.find_by_email(tenant, "new@example.test")
            .await
            .unwrap()
            .is_some()
    );
}

#[tokio::test]
async fn selected_user_write_conflicts_with_concurrent_deletion() {
    let (repo, db, tenant, _, _container) = fixture().await;
    let user = repo
        .create(tenant, profile("same@example.test"))
        .await
        .unwrap();
    let tx = repo.begin_transaction(tenant).await.unwrap();
    tx.find_by_email(tenant, "same@example.test").await.unwrap();

    tx.update_profile(tenant, user.id, user.profile)
        .await
        .unwrap();
    repo.delete(tenant, user.id).await.unwrap();
    assert_transaction_conflict(tx.commit().await);
    assert_eq!(counts(&db).await, (0, 0));
}

#[tokio::test]
async fn selected_user_write_conflicts_with_concurrent_identity_removal() {
    let (repo, db, tenant, _, _container) = fixture().await;
    let user = repo
        .create(tenant, profile("same@example.test"))
        .await
        .unwrap();
    let mapping = repo
        .create_identity(tenant, user.id, identity("issuer", "subject"))
        .await
        .unwrap();
    let reader = repo.begin_transaction(tenant).await.unwrap();

    let before = repo.get(tenant, user.id).await.unwrap().unwrap();
    reader
        .update_profile(tenant, user.id, user.profile.clone())
        .await
        .unwrap();
    db.query("DELETE $identity")
        .bind(("identity", RecordId::from(mapping.id)))
        .await
        .unwrap()
        .check()
        .unwrap();
    assert_transaction_conflict(reader.commit().await);
    assert_eq!(counts(&db).await, (1, 0));
    let after = repo.get(tenant, user.id).await.unwrap().unwrap();
    assert_eq!(after.revision, before.revision + 1);
    assert_eq!(after.profile_synced_at, before.profile_synced_at);
}

#[tokio::test]
async fn same_external_identity_cannot_be_created_for_different_users_concurrently() {
    let (repo, db, tenant, _, _container) = fixture().await;
    let first_user = repo
        .create(tenant, profile("first@example.test"))
        .await
        .unwrap();
    let second_user = repo
        .create(tenant, profile("second@example.test"))
        .await
        .unwrap();
    let first = repo.begin_transaction(tenant).await.unwrap();
    let second = repo.begin_transaction(tenant).await.unwrap();
    first
        .create_identity(tenant, first_user.id, identity("issuer", "subject"))
        .await
        .unwrap();
    second
        .create_identity(tenant, second_user.id, identity("issuer", "subject"))
        .await
        .unwrap();
    first.commit().await.unwrap();
    assert_transaction_conflict(second.commit().await);
    assert_eq!(counts(&db).await, (2, 1));
}

#[tokio::test]
async fn existing_identity_logins_commit_independently() {
    let (repo, _, tenant, _, _container) = fixture().await;
    let first_user = repo
        .create(tenant, profile("first@example.test"))
        .await
        .unwrap();
    let second_user = repo
        .create(tenant, profile("second@example.test"))
        .await
        .unwrap();
    let first_identity = identity("issuer", "first");
    let second_identity = identity("issuer", "second");
    repo.create_identity(tenant, first_user.id, first_identity.clone())
        .await
        .unwrap();
    repo.create_identity(tenant, second_user.id, second_identity.clone())
        .await
        .unwrap();
    let first = repo.begin_transaction(tenant).await.unwrap();
    let second = repo.begin_transaction(tenant).await.unwrap();
    let mut first_profile = first
        .find_by_identity(tenant, &first_identity)
        .await
        .unwrap()
        .unwrap()
        .profile;
    let mut second_profile = second
        .find_by_identity(tenant, &second_identity)
        .await
        .unwrap()
        .unwrap()
        .profile;
    first_profile.display_name = "First".into();
    second_profile.display_name = "Second".into();
    first
        .update_profile(tenant, first_user.id, first_profile)
        .await
        .unwrap();
    second
        .update_profile(tenant, second_user.id, second_profile)
        .await
        .unwrap();
    first.commit().await.unwrap();
    second.commit().await.unwrap();
}

#[tokio::test]
async fn selected_user_writes_conflict_with_concurrent_status_changes() {
    let (repo, _, tenant, _, _container) = fixture().await;
    let user = repo
        .create(tenant, profile("same@example.test"))
        .await
        .unwrap();
    for status in [UserStatus::Inactive, UserStatus::Active] {
        let tx = repo.begin_transaction(tenant).await.unwrap();
        assert!(
            tx.find_by_email(tenant, "same@example.test")
                .await
                .unwrap()
                .is_some()
        );

        tx.update_profile(tenant, user.id, user.profile.clone())
            .await
            .unwrap();
        let updated = repo.update_status(tenant, user.id, status).await.unwrap();
        assert_eq!(updated.status, status);
        assert_eq!(updated.profile_synced_at, user.profile_synced_at);
        assert_transaction_conflict(tx.commit().await);
    }
}

#[tokio::test]
async fn email_uniqueness_includes_inactive_users_and_cannot_be_bypassed() {
    let (repo, db, tenant, _, _container) = fixture().await;
    let first = repo
        .create(tenant, profile("Alice@example.test"))
        .await
        .unwrap();
    repo.update_status(tenant, first.id, UserStatus::Inactive)
        .await
        .unwrap();
    assert!(matches!(
        repo.create(tenant, profile("ALICE@example.test")).await,
        Err(UserRepositoryError::EmailConflict)
    ));
    let second = repo
        .create(tenant, profile("second@example.test"))
        .await
        .unwrap();
    assert!(matches!(
        repo.update_profile(tenant, second.id, profile("alice@example.test"))
            .await,
        Err(UserRepositoryError::EmailConflict)
    ));
    assert_eq!(
        repo.get(tenant, second.id).await.unwrap().unwrap().profile,
        second.profile
    );
    let error = db.query("CREATE user SET display_name = 'Bypass', email = 'alice@example.test', email_key = 'different', email_verified = false")
        .await.unwrap().check().unwrap_err();
    assert!(matches!(
        UserRepositoryError::from(error),
        UserRepositoryError::EmailConflict
    ));
    assert_eq!(counts(&db).await, (2, 0));
}

#[tokio::test]
async fn schema_controls_timestamps_for_unchanged_profile_syncs() {
    let (repo, db, tenant, _, _container) = fixture().await;
    // A deterministic schema default distinguishes database-generated times from the app clock.
    db.query("DEFINE FIELD OVERWRITE profile_synced_at ON user TYPE datetime DEFAULT ALWAYS d'2000-01-01T00:00:00Z';")
        .await.unwrap().check().unwrap();
    let user = repo
        .create(tenant, profile("a@example.test"))
        .await
        .unwrap();
    let initial = chrono::DateTime::parse_from_rfc3339("2000-01-01T00:00:00Z")
        .unwrap()
        .to_utc();
    assert_eq!(user.profile_synced_at, initial);

    db.query("DEFINE FIELD OVERWRITE profile_synced_at ON user TYPE datetime DEFAULT ALWAYS d'2001-01-01T00:00:00Z';")
        .await.unwrap().check().unwrap();
    let inactive = repo
        .update_status(tenant, user.id, UserStatus::Inactive)
        .await
        .unwrap();
    assert_eq!(inactive.profile_synced_at, initial);
    repo.create_identity(tenant, user.id, identity("issuer", "subject"))
        .await
        .unwrap();
    assert_eq!(
        repo.get(tenant, user.id)
            .await
            .unwrap()
            .unwrap()
            .profile_synced_at,
        initial
    );

    let synced = repo
        .update_profile(tenant, user.id, user.profile.clone())
        .await
        .unwrap();
    let refreshed = chrono::DateTime::parse_from_rfc3339("2001-01-01T00:00:00Z")
        .unwrap()
        .to_utc();
    assert_eq!(synced.profile_synced_at, refreshed);
    assert_eq!(synced.profile, user.profile);
    assert_eq!(synced.status, UserStatus::Inactive);
    assert_eq!(synced.created_at, user.created_at);
}

#[tokio::test]
async fn schema_id_defaults_generate_uuid_record_keys_for_table_only_creates() {
    let (repo, db, tenant, _, _container) = fixture().await;

    let stored: Option<SurrealUser> = db
        .create("user")
        .content(surrealdb::types::object! {
            display_name: "Alice",
            email: "generated@example.test",
            email_verified: true,
        })
        .await
        .unwrap();
    let stored = stored.unwrap();
    let user: canopy_server_repositories::users::User = stored.into();
    assert_eq!(Uuid::from(user.id).get_version_num(), 4);

    #[derive(Debug, SurrealValue)]
    struct GeneratedIdentity {
        id: RecordId,
        user: RecordId,
    }
    let owner = RecordId::from(user.id);
    let mut generated_ids = Vec::new();
    for issuer in ["first-issuer", "second-issuer"] {
        let stored: Option<GeneratedIdentity> = db
            .create("user_identity")
            .content(surrealdb::types::object! {
                user: owner.clone(),
                issuer: issuer,
                subject: "subject",
            })
            .await
            .unwrap();
        let stored = stored.unwrap();
        assert_eq!(stored.user, owner);
        let surrealdb::types::RecordIdKey::Uuid(id) = stored.id.key else {
            panic!("schema default did not generate a UUID key");
        };
        let id: Uuid = id.into();
        assert_eq!(id.get_version_num(), 4);
        generated_ids.push(id);
        assert_eq!(
            repo.find_by_identity(tenant, &identity(issuer, "subject"))
                .await
                .unwrap()
                .unwrap()
                .id,
            user.id
        );
    }
    assert_ne!(generated_ids[0], generated_ids[1]);
    assert_eq!(counts(&db).await, (1, 2));
}

#[tokio::test]
async fn tenant_repository_uses_typed_record_ids() {
    use canopy_server_repositories::{
        surreal_db::tenant::SurrealTenantRepository,
        tenant::{AuthConfig, NewTenant, TenantOidcConfig, TenantRepository},
    };

    let (_, db, _, _, _container) = fixture().await;
    let pool = SurrealClientPool::new(
        db.as_ref().clone(),
        Config {
            max_capacity: 100,
            idle_time: Duration::from_secs(60),
        },
    );
    pool.client("sys_admin", "tenants")
        .await
        .unwrap()
        .query(include_str!("../src/surreal_db/init_tenants.surql"))
        .await
        .unwrap()
        .check()
        .unwrap();
    let repository = SurrealTenantRepository::new(pool);
    let auth = |issuer: &str| {
        AuthConfig::Oidc(TenantOidcConfig {
            issuer_url: issuer.into(),
            client_id: "client".into(),
            client_secret: "secret".into(),
        })
    };
    let tenant = repository
        .create(NewTenant {
            auth: auth("https://old.example"),
        })
        .await
        .unwrap();
    assert_eq!(
        tenant.id.to_string().parse::<Uuid>().unwrap(),
        Uuid::from(tenant.id)
    );
    assert_eq!(
        repository.get(tenant.id).await.unwrap().unwrap().id,
        tenant.id
    );
    let updated = repository
        .update_auth_config(tenant.id, auth("https://new.example"))
        .await
        .unwrap();
    assert_eq!(updated.id, tenant.id);
    let AuthConfig::Oidc(config) = updated.auth;
    assert_eq!(config.issuer_url, "https://new.example");
    assert_eq!(
        repository.delete(tenant.id).await.unwrap().unwrap().id,
        tenant.id
    );
    assert!(repository.get(tenant.id).await.unwrap().is_none());
}

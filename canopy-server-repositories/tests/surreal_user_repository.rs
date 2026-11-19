use std::{sync::Arc, time::Duration};

use canopy_server_repositories::{
    surreal_db::{
        Config, SurrealClientPool,
        user::{SurrealUser, SurrealUserRepository},
    },
    tenant::TenantId,
    users::{
        OIDCInfo, Profile, User, UserId, UserIdentity, UserRepository, UserRepositoryError,
        UserRepositoryTransaction, UserStatus,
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
    let db = Arc::clone(&client.client(&tenant_id.to_string(), "app").await.unwrap());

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

/// Normalize the two APIs so the same CRUD assertions cover both execution paths.
enum UserOperations<'a> {
    Regular(&'a dyn UserRepository, TenantId),
    Transaction(&'a dyn UserRepositoryTransaction),
}

impl UserOperations<'_> {
    async fn create(&self, profile: Profile) -> Result<User, UserRepositoryError> {
        match self {
            Self::Regular(repo, tenant) => repo.create(*tenant, profile).await,
            Self::Transaction(tx) => tx.create(profile).await,
        }
    }

    async fn get(&self, id: UserId) -> Result<Option<User>, UserRepositoryError> {
        match self {
            Self::Regular(repo, tenant) => repo.get(*tenant, id).await,
            Self::Transaction(tx) => tx.get(id).await,
        }
    }

    async fn find_by_identity(
        &self,
        identity: &OIDCInfo,
    ) -> Result<Option<User>, UserRepositoryError> {
        match self {
            Self::Regular(repo, tenant) => repo.find_by_identity(*tenant, identity).await,
            Self::Transaction(tx) => tx.find_by_identity(identity).await,
        }
    }

    async fn find_by_email(&self, email: &str) -> Result<Option<User>, UserRepositoryError> {
        match self {
            Self::Regular(repo, tenant) => repo.find_by_email(*tenant, email).await,
            Self::Transaction(tx) => tx.find_by_email(email).await,
        }
    }

    async fn create_identity(
        &self,
        user_id: UserId,
        identity: OIDCInfo,
    ) -> Result<UserIdentity, UserRepositoryError> {
        match self {
            Self::Regular(repo, tenant) => repo.create_identity(*tenant, user_id, identity).await,
            Self::Transaction(tx) => tx.create_identity(user_id, identity).await,
        }
    }

    async fn update_profile(
        &self,
        id: UserId,
        profile: Profile,
    ) -> Result<User, UserRepositoryError> {
        match self {
            Self::Regular(repo, tenant) => repo.update_profile(*tenant, id, profile).await,
            Self::Transaction(tx) => tx.update_profile(id, profile).await,
        }
    }

    async fn update_status(
        &self,
        id: UserId,
        status: UserStatus,
    ) -> Result<User, UserRepositoryError> {
        match self {
            Self::Regular(repo, tenant) => repo.update_status(*tenant, id, status).await,
            Self::Transaction(tx) => tx.update_status(id, status).await,
        }
    }

    async fn delete(&self, id: UserId) -> Result<Option<User>, UserRepositoryError> {
        match self {
            Self::Regular(repo, tenant) => repo.delete(*tenant, id).await,
            Self::Transaction(tx) => tx.delete(id).await,
        }
    }
}

/// The exact same persistence contract runs against both execution paths.
async fn crud_contract(repo: UserOperations<'_>) {
    assert!(
        repo.get(UserId::from(Uuid::new_v4()))
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        repo.find_by_identity(&identity("issuer", "missing"))
            .await
            .unwrap()
            .is_none()
    );
    let first = repo.create(profile("shared@example.test")).await.unwrap();
    let second = repo.create(profile("second@example.test")).await.unwrap();
    assert_ne!(first.id, second.id);
    assert_eq!(first.status, UserStatus::Active);
    assert_eq!(first.revision, 1);
    assert_eq!(second.status, UserStatus::Active);
    assert_eq!(
        repo.get(first.id).await.unwrap().unwrap().profile,
        first.profile
    );
    // Lookup includes unverified cached addresses and uses the database's case folding.
    assert_eq!(
        repo.find_by_email("SHARED@example.test")
            .await
            .unwrap()
            .unwrap()
            .id,
        first.id
    );

    let external = identity("https://issuer.example/", "CaseSensitive");
    let mapping = repo
        .create_identity(first.id, external.clone())
        .await
        .unwrap();
    let after_identity_creation = repo.get(first.id).await.unwrap().unwrap();
    assert_eq!(after_identity_creation.revision, first.revision + 1);
    assert_eq!(
        after_identity_creation.profile_synced_at,
        first.profile_synced_at
    );
    assert_eq!(mapping.user, first.id);
    assert_eq!(mapping.oidc, external);
    assert_eq!(
        repo.find_by_identity(&external).await.unwrap().unwrap().id,
        first.id
    );
    assert!(
        repo.find_by_identity(&identity("https://issuer.example", "CaseSensitive"))
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        repo.find_by_identity(&identity("https://issuer.example/", "casesensitive"))
            .await
            .unwrap()
            .is_none()
    );
    repo.create_identity(first.id, identity("another", "subject"))
        .await
        .unwrap();

    let before_status = repo.get(first.id).await.unwrap().unwrap();
    let inactive = repo
        .update_status(first.id, UserStatus::Inactive)
        .await
        .unwrap();
    assert_eq!(inactive.id, first.id);
    assert_eq!(inactive.status, UserStatus::Inactive);
    assert_eq!(inactive.revision, before_status.revision + 1);
    assert_eq!(inactive.profile, first.profile);
    assert_eq!(inactive.created_at, first.created_at);
    assert_eq!(inactive.profile_synced_at, first.profile_synced_at);
    assert_eq!(
        repo.get(first.id).await.unwrap().unwrap().status,
        UserStatus::Inactive
    );
    assert_eq!(
        repo.find_by_identity(&external)
            .await
            .unwrap()
            .unwrap()
            .status,
        UserStatus::Inactive
    );
    // The repository returns inactive users too; eligibility is a service policy.
    let matched = repo
        .find_by_email("shared@example.test")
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
        .update_profile(first.id, changed.clone())
        .await
        .unwrap();
    assert_eq!(updated.profile, changed);
    assert_eq!(updated.status, UserStatus::Inactive);
    assert_eq!(updated.revision, inactive.revision + 1);
    assert_eq!(updated.created_at, first.created_at);
    assert_eq!(
        repo.find_by_identity(&external).await.unwrap().unwrap().id,
        first.id
    );
    assert_eq!(
        repo.find_by_identity(&identity("another", "subject"))
            .await
            .unwrap()
            .unwrap()
            .id,
        first.id
    );
    assert!(updated.profile_synced_at > first.profile_synced_at);
    assert!(
        repo.find_by_email("shared@example.test")
            .await
            .unwrap()
            .is_none()
    );

    let active = repo
        .update_status(first.id, UserStatus::Active)
        .await
        .unwrap();
    assert_eq!(active.status, UserStatus::Active);
    assert_eq!(active.revision, updated.revision + 1);
    assert_eq!(active.profile, updated.profile);
    assert_eq!(active.profile_synced_at, updated.profile_synced_at);
    assert_eq!(active.created_at, first.created_at);

    assert_eq!(repo.delete(first.id).await.unwrap().unwrap().id, first.id);
    assert!(repo.delete(first.id).await.unwrap().is_none());
    assert!(repo.find_by_identity(&external).await.unwrap().is_none());
    assert!(
        repo.find_by_identity(&identity("another", "subject"))
            .await
            .unwrap()
            .is_none()
    );
    assert!(repo.get(second.id).await.unwrap().is_some());
}

#[tokio::test]
async fn regular_repository_crud() {
    let (repo, db, tenant, _, _container) = fixture().await;
    crud_contract(UserOperations::Regular(&repo, tenant)).await;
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
    crud_contract(UserOperations::Transaction(tx.as_ref())).await;
    let user = tx.create(profile("a@example.test")).await.unwrap();
    let mapping = tx
        .create_identity(user.id, identity("issuer", "subject"))
        .await
        .unwrap();
    assert_eq!(tx.get(user.id).await.unwrap().unwrap().id, user.id);
    assert!(tx.find_by_email("a@example.test").await.unwrap().is_some());
    assert_eq!(
        tx.find_by_identity(&mapping.oidc)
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
        tx.update_profile(user.id, changed.clone())
            .await
            .unwrap()
            .profile,
        changed
    );
    let temporary = tx.create(profile("temporary@example.test")).await.unwrap();
    tx.create_identity(temporary.id, identity("issuer", "temporary"))
        .await
        .unwrap();
    tx.delete(temporary.id).await.unwrap();
    assert!(tx.get(temporary.id).await.unwrap().is_none());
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
    tx.update_profile(original.id, changed).await.unwrap();
    assert_eq!(
        tx.update_status(original.id, UserStatus::Inactive)
            .await
            .unwrap()
            .status,
        UserStatus::Inactive
    );
    assert_eq!(
        repo.get(tenant, original.id).await.unwrap().unwrap().status,
        UserStatus::Active
    );
    tx.delete(original.id).await.unwrap();
    assert!(
        tx.find_by_identity(&identity("issuer", "original"))
            .await
            .unwrap()
            .is_none()
    );
    let transient = tx.create(profile("transient@example.test")).await.unwrap();
    tx.create_identity(transient.id, identity("issuer", "transient"))
        .await
        .unwrap();
    assert!(tx.get(original.id).await.unwrap().is_none());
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
    let user = tx.create(profile("a@example.test")).await.unwrap();
    assert!(
        tx.create_identity(user.id, identity("issuer", "reject"))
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
        let pending = tx.create(profile("pending@example.test")).await.unwrap();
        let error = tx.create_identity(owner, oidc).await.unwrap_err();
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
    tx.create_identity(user.id, identity("issuer", "subject"))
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
    tx.delete(user.id).await.unwrap();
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
    let other = repo.get(other_tenant, other.id).await.unwrap().unwrap();
    assert!(repo.get(other_tenant, first.id).await.unwrap().is_none());
    assert_eq!(
        repo.find_by_identity(other_tenant, &identity("issuer", "subject"))
            .await
            .unwrap()
            .unwrap()
            .id,
        other.id
    );
    // The tenant is fixed when the transaction begins; operations take no tenant ID.
    let tx = repo.begin_transaction(tenant).await.unwrap();
    assert!(tx.get(other.id).await.unwrap().is_none());
    assert_eq!(
        tx.find_by_email("same@example.test")
            .await
            .unwrap()
            .unwrap()
            .id,
        first.id
    );
    assert_eq!(
        tx.find_by_identity(&identity("issuer", "subject"))
            .await
            .unwrap()
            .unwrap()
            .id,
        first.id
    );
    assert!(tx.delete(other.id).await.unwrap().is_none());
    let scoped = tx.create(profile("scoped@example.test")).await.unwrap();
    tx.commit().await.unwrap();
    assert!(repo.get(tenant, scoped.id).await.unwrap().is_some());
    assert!(repo.get(other_tenant, scoped.id).await.unwrap().is_none());
    assert_eq!(counts(&db).await, (2, 1));

    // Cancel each failed operation independently, as required by the transaction contract.
    let tx = repo.begin_transaction(tenant).await.unwrap();
    assert!(matches!(
        tx.create_identity(other.id, identity("issuer", "wrong"))
            .await,
        Err(UserRepositoryError::NotFound)
    ));
    tx.cancel().await.unwrap();

    let tx = repo.begin_transaction(tenant).await.unwrap();
    assert!(matches!(
        tx.update_profile(other.id, profile("wrong@example.test"))
            .await,
        Err(UserRepositoryError::NotFound)
    ));
    tx.cancel().await.unwrap();

    let tx = repo.begin_transaction(tenant).await.unwrap();
    assert!(matches!(
        tx.update_status(other.id, UserStatus::Inactive).await,
        Err(UserRepositoryError::NotFound)
    ));
    tx.cancel().await.unwrap();

    let unchanged = repo.get(other_tenant, other.id).await.unwrap().unwrap();
    assert_eq!(unchanged.profile, other.profile);
    assert_eq!(unchanged.status, other.status);
    assert_eq!(unchanged.revision, other.revision);
    assert_eq!(
        repo.find_by_identity(other_tenant, &identity("issuer", "subject"))
            .await
            .unwrap()
            .unwrap()
            .id,
        other.id
    );
}

#[tokio::test]
async fn unrelated_transactions_commit_independently() {
    let (repo, db, tenant, _, _container) = fixture().await;
    let first = repo.begin_transaction(tenant).await.unwrap();
    let second = repo.begin_transaction(tenant).await.unwrap();
    assert!(
        first
            .find_by_email("first@example.test")
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        second
            .find_by_email("second@example.test")
            .await
            .unwrap()
            .is_none()
    );
    let first_user = first.create(profile("first@example.test")).await.unwrap();
    first
        .create_identity(first_user.id, identity("issuer", "first"))
        .await
        .unwrap();
    let second_user = second.create(profile("second@example.test")).await.unwrap();
    second
        .create_identity(second_user.id, identity("issuer", "second"))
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
        tx.find_by_email("same@example.test")
            .await
            .unwrap()
            .is_none()
    );
    let pending = tx.create(profile("unrelated@example.test")).await.unwrap();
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
            tx.find_by_email("same@example.test")
                .await
                .unwrap()
                .is_none()
        );
    }
    let first_user = first.create(profile("same@example.test")).await.unwrap();
    let second_user = second.create(profile("same@example.test")).await.unwrap();
    first
        .create_identity(first_user.id, identity("issuer", "first"))
        .await
        .unwrap();
    second
        .create_identity(second_user.id, identity("issuer", "second"))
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
        .update_profile(user.id, user.profile.clone())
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
        .create_identity(user.id, identity("issuer", "first"))
        .await
        .unwrap();
    second
        .create_identity(user.id, identity("issuer", "second"))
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
        tx.find_by_email("old@example.test")
            .await
            .unwrap()
            .is_some()
    );
    assert!(
        tx.find_by_email("new@example.test")
            .await
            .unwrap()
            .is_none()
    );
    repo.update_profile(tenant, user.id, profile("new@example.test"))
        .await
        .unwrap();
    assert!(
        tx.find_by_email("old@example.test")
            .await
            .unwrap()
            .is_some()
    );
    assert!(
        tx.find_by_email("new@example.test")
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
    tx.find_by_email("same@example.test").await.unwrap();

    tx.update_profile(user.id, user.profile).await.unwrap();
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
        .update_profile(user.id, user.profile.clone())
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
        .create_identity(first_user.id, identity("issuer", "subject"))
        .await
        .unwrap();
    second
        .create_identity(second_user.id, identity("issuer", "subject"))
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
        .find_by_identity(&first_identity)
        .await
        .unwrap()
        .unwrap()
        .profile;
    let mut second_profile = second
        .find_by_identity(&second_identity)
        .await
        .unwrap()
        .unwrap()
        .profile;
    first_profile.display_name = "First".into();
    second_profile.display_name = "Second".into();
    first
        .update_profile(first_user.id, first_profile)
        .await
        .unwrap();
    second
        .update_profile(second_user.id, second_profile)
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
            tx.find_by_email("same@example.test")
                .await
                .unwrap()
                .is_some()
        );

        tx.update_profile(user.id, user.profile.clone())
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
        plugin_instance::PluginInstanceId,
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
            redirect_uri: "https://app.example/auth/callback".into(),
            max_age_seconds: Some(300),
        })
    };
    let tenant = repository
        .create(NewTenant {
            slug: "Acme".parse().unwrap(),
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
    assert_eq!(tenant.slug.as_ref(), "acme");
    assert_eq!(
        repository
            .get_by_slug(&"ACME".parse().unwrap())
            .await
            .unwrap()
            .unwrap()
            .id,
        tenant.id
    );
    assert!(
        repository
            .get_by_slug(&"missing".parse().unwrap())
            .await
            .unwrap()
            .is_none()
    );
    assert!(matches!(
        repository
            .create(NewTenant {
                slug: "ACME".parse().unwrap(),
                auth: auth("https://duplicate.example")
            })
            .await,
        Err(canopy_server_repositories::tenant::TenantRepositoryError::SlugConflict)
    ));

    let (first, second) = tokio::join!(
        repository.create(NewTenant {
            slug: "shared".parse().unwrap(),
            auth: auth("https://first.example")
        }),
        repository.create(NewTenant {
            slug: "shared".parse().unwrap(),
            auth: auth("https://second.example")
        }),
    );
    assert_eq!(usize::from(first.is_ok()) + usize::from(second.is_ok()), 1);
    assert!(
        repository
            .get_by_slug(&"shared".parse().unwrap())
            .await
            .unwrap()
            .is_some()
    );

    assert_eq!(tenant.root_plugin_instance, None);

    let root_id = PluginInstanceId::from(Uuid::new_v4());

    let updated = repository
        .set_root_plugin_instance(tenant.id, Some(root_id))
        .await
        .unwrap();

    assert_eq!(updated.root_plugin_instance, Some(root_id));

    assert_eq!(
        repository
            .get_by_slug(&tenant.slug)
            .await
            .unwrap()
            .unwrap()
            .root_plugin_instance,
        Some(root_id)
    );

    let updated = repository
        .update_auth_config(tenant.id, auth("https://new.example"))
        .await
        .unwrap();

    assert_eq!(updated.id, tenant.id);
    assert_eq!(updated.slug.as_ref(), "acme");
    assert_eq!(updated.root_plugin_instance, Some(root_id));

    let AuthConfig::Oidc(config) = updated.auth else {
        panic!("expected OIDC configuration");
    };

    assert_eq!(config.issuer_url, "https://new.example");
    assert_eq!(config.redirect_uri, "https://app.example/auth/callback");
    assert_eq!(config.max_age_seconds, Some(300));
    repository
        .update_auth_config(tenant.id, AuthConfig::Disabled)
        .await
        .unwrap();
    assert!(matches!(
        repository.get(tenant.id).await.unwrap().unwrap().auth,
        AuthConfig::Disabled
    ));

    let updated = repository
        .set_root_plugin_instance(tenant.id, None)
        .await
        .unwrap();

    assert_eq!(updated.root_plugin_instance, None);

    assert_eq!(
        repository
            .get(tenant.id)
            .await
            .unwrap()
            .unwrap()
            .root_plugin_instance,
        None
    );

    assert_eq!(
        repository.delete(tenant.id).await.unwrap().unwrap().id,
        tenant.id
    );
    assert!(repository.get(tenant.id).await.unwrap().is_none());
}

#[tokio::test]
async fn pending_login_roundtrips_bindings_and_is_consumed_once_within_its_tenant() {
    use canopy_server_repositories::{
        pending_login::{PendingLogin, PendingLoginRepository},
        surreal_db::pending_login::SurrealPendingLoginRepository,
    };

    let (_, db, tenant_id, other_tenant_id, _container) = fixture().await;
    let pool = SurrealClientPool::new(
        db.as_ref().clone(),
        Config {
            max_capacity: 100,
            idle_time: Duration::from_secs(60),
        },
    );
    let repository = SurrealPendingLoginRepository::new(pool);
    let created_at = chrono::Utc::now();
    let pending = PendingLogin {
        tenant_id,
        state: "state".into(),
        nonce: "nonce".into(),
        pkce_verifier: "verifier".into(),
        browser_binding_hash: "browser-hash".into(),
        expected_issuer: "https://idp.example".into(),
        oidc_config_hash: "config-hash".into(),
        redirect_uri: "https://app.example/auth/callback".into(),
        max_age_seconds: Some(0),
        created_at,
        return_path: "/".into(),
        expires_at: created_at + chrono::Duration::minutes(10),
    };

    assert_eq!(
        repository.create(tenant_id, pending.clone()).await.unwrap(),
        pending
    );
    assert!(
        repository
            .consume(other_tenant_id, &pending.state)
            .await
            .unwrap()
            .is_none()
    );

    let (first, second) = tokio::join!(
        repository.consume(tenant_id, &pending.state),
        repository.consume(tenant_id, &pending.state)
    );
    let consumed: Vec<_> = [first.unwrap(), second.unwrap()]
        .into_iter()
        .flatten()
        .collect();

    assert_eq!(consumed, vec![pending.clone()]);
    assert!(
        repository
            .consume(tenant_id, &pending.state)
            .await
            .unwrap()
            .is_none()
    );
}

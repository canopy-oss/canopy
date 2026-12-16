use std::collections::VecDeque;

use canopy_server_repositories::{
    pending_login::MockPendingLoginRepository,
    tenant::MockTenantRepository,
    users::{MockUserRepository, MockUserRepositoryTransaction, UserIdentity},
};
use mockall::{Sequence, predicate::eq};
use uuid::Uuid;

use super::*;

fn tenant() -> TenantId {
    Uuid::from_u128(1).into()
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

fn user(email: &str) -> User {
    User {
        id: Uuid::from_u128(2).into(),
        kind: canopy_server_repositories::users::UserKind::Human,
        status: UserStatus::Active,
        role: canopy_server_repositories::users::UserRole::Member,
        revision: 1,
        profile: profile(email),
        description: None,
        created_by: None,
        created_at: "2026-01-01T00:00:00Z".parse().unwrap(),
        profile_synced_at: "2026-01-01T00:00:00Z".parse().unwrap(),
    }
}

fn engine_error(message: &str) -> UserRepositoryError {
    UserRepositoryError::EngineError(std::io::Error::other(message).into())
}

fn service(transactions: Vec<MockUserRepositoryTransaction>) -> AuthenticationService {
    let mut repository = MockUserRepository::new();
    let mut transactions = VecDeque::from(transactions);

    repository
        .expect_begin_transaction()
        .with(eq(tenant()))
        .times(transactions.len())
        .returning(move |_| {
            let transaction: Box<dyn UserRepositoryTransaction> =
                Box::new(transactions.pop_front().unwrap());

            Ok(transaction)
        });

    AuthenticationService::new(
        Arc::new(repository),
        Arc::new(MockTenantRepository::new()),
        Arc::new(MockPendingLoginRepository::new()),
        super::test_support::session_tokens(),
    )
}

fn expect_identity(
    transaction: &mut MockUserRepositoryTransaction,
    sequence: &mut Sequence,
    oidc: OIDCInfo,
    result: Option<User>,
) {
    transaction
        .expect_find_by_identity()
        .with(eq(oidc))
        .once()
        .in_sequence(sequence)
        .return_once(move |_| Ok(result));
}

fn expect_email(
    transaction: &mut MockUserRepositoryTransaction,
    sequence: &mut Sequence,
    email: &str,
    result: Option<User>,
) {
    transaction
        .expect_find_by_email()
        .with(eq(email.to_owned()))
        .once()
        .in_sequence(sequence)
        .return_once(move |_| Ok(result));
}

fn expect_link(
    transaction: &mut MockUserRepositoryTransaction,
    sequence: &mut Sequence,
    owner: &User,
    oidc: OIDCInfo,
) {
    let mapping = UserIdentity {
        id: Uuid::from_u128(3).into(),
        user: owner.id,
        oidc: oidc.clone(),
        created_at: owner.created_at,
    };

    transaction
        .expect_create_identity()
        .with(eq(owner.id), eq(oidc))
        .once()
        .in_sequence(sequence)
        .return_once(move |_, _| Ok(mapping));
}

fn expect_sync(
    transaction: &mut MockUserRepositoryTransaction,
    sequence: &mut Sequence,
    current: &User,
    profile: Profile,
) -> User {
    let updated = User {
        profile: profile.clone(),
        revision: current.revision + 1,
        profile_synced_at: "2026-01-01T00:00:01Z".parse().unwrap(),
        ..current.clone()
    };

    let returned = updated.clone();

    transaction
        .expect_update_profile()
        .with(eq(current.id), eq(profile))
        .once()
        .in_sequence(sequence)
        .return_once(move |_, _| Ok(returned));

    updated
}

fn expect_commit(transaction: &mut MockUserRepositoryTransaction, sequence: &mut Sequence) {
    transaction
        .expect_commit()
        .once()
        .in_sequence(sequence)
        .return_once(|| Ok(()));
}

fn expect_rollback(transaction: &mut MockUserRepositoryTransaction, sequence: &mut Sequence) {
    transaction
        .expect_rollback()
        .once()
        .in_sequence(sequence)
        .return_once(|| Ok(()));
}

#[tokio::test]
async fn provisioning_returns_the_final_user_after_linking_and_committing() {
    let oidc = identity("issuer", "subject");
    let created = user("a@example.test");
    let mut final_user = created.clone();
    final_user.revision = 2;
    let returned = final_user.clone();

    let mut transaction = MockUserRepositoryTransaction::new();
    let mut sequence = Sequence::new();

    expect_identity(&mut transaction, &mut sequence, oidc.clone(), None);

    expect_email(
        &mut transaction,
        &mut sequence,
        &created.profile.email,
        None,
    );

    let stored = created.clone();

    transaction
        .expect_create()
        .with(eq(NewUser::Human(created.profile.clone())))
        .once()
        .in_sequence(&mut sequence)
        .return_once(move |_| Ok(stored));

    expect_link(&mut transaction, &mut sequence, &created, oidc.clone());

    transaction
        .expect_get()
        .with(eq(created.id))
        .once()
        .in_sequence(&mut sequence)
        .return_once(move |_| Ok(Some(returned)));

    expect_commit(&mut transaction, &mut sequence);

    let result = service(vec![transaction])
        .get_or_create_user(tenant(), oidc, created.profile)
        .await
        .unwrap();

    assert_eq!(result.id, final_user.id);
    assert_eq!(result.revision, final_user.revision);
    assert_eq!(result.profile, final_user.profile);
}

#[tokio::test]
async fn known_identity_refreshes_the_profile_and_preserves_an_omitted_avatar() {
    let oidc = identity("issuer", "subject");
    let current = user("a@example.test");

    let mut incoming = current.profile.clone();
    incoming.display_name = "Updated".into();
    incoming.avatar_url = None;

    let mut synced = incoming.clone();
    synced.avatar_url = current.profile.avatar_url.clone();

    let mut transaction = MockUserRepositoryTransaction::new();
    let mut sequence = Sequence::new();

    expect_identity(
        &mut transaction,
        &mut sequence,
        oidc.clone(),
        Some(current.clone()),
    );

    expect_email(
        &mut transaction,
        &mut sequence,
        &incoming.email,
        Some(current.clone()),
    );

    let expected = expect_sync(&mut transaction, &mut sequence, &current, synced);

    expect_commit(&mut transaction, &mut sequence);

    let result = service(vec![transaction])
        .get_or_create_user(tenant(), oidc, incoming)
        .await
        .unwrap();

    assert_eq!(result.id, current.id);
    assert_eq!(result.created_at, current.created_at);
    assert_eq!(result.role, current.role);
    assert_eq!(result.profile, expected.profile);
}

#[tokio::test]
async fn new_issuer_links_an_existing_user_instead_of_provisioning() {
    let oidc = identity("new-issuer", "new-subject");
    let mut current = user("Alice@example.test");
    current.role = canopy_server_repositories::users::UserRole::Owner;

    let incoming = profile("ALICE@example.test");

    let mut transaction = MockUserRepositoryTransaction::new();
    let mut sequence = Sequence::new();

    expect_identity(&mut transaction, &mut sequence, oidc.clone(), None);

    expect_email(
        &mut transaction,
        &mut sequence,
        &incoming.email,
        Some(current.clone()),
    );

    expect_link(&mut transaction, &mut sequence, &current, oidc.clone());

    let expected = expect_sync(&mut transaction, &mut sequence, &current, incoming.clone());

    expect_commit(&mut transaction, &mut sequence);

    let result = service(vec![transaction])
        .get_or_create_user(tenant(), oidc, incoming)
        .await
        .unwrap();

    assert_eq!(result.id, current.id);
    assert_eq!(result.created_at, current.created_at);
    assert_eq!(result.role, current.role);
    assert_eq!(result.profile, expected.profile);
}

#[tokio::test]
async fn conflicting_subject_cancels_without_provisioning_or_syncing() {
    let oidc = identity("issuer", "different-subject");
    let current = user("a@example.test");

    let mut transaction = MockUserRepositoryTransaction::new();
    let mut sequence = Sequence::new();

    expect_identity(&mut transaction, &mut sequence, oidc.clone(), None);

    expect_email(
        &mut transaction,
        &mut sequence,
        &current.profile.email,
        Some(current.clone()),
    );

    transaction
        .expect_create_identity()
        .with(eq(current.id), eq(oidc.clone()))
        .once()
        .in_sequence(&mut sequence)
        .return_once(|_, _| Err(UserRepositoryError::IdentityConflict));

    expect_rollback(&mut transaction, &mut sequence);

    let result = service(vec![transaction])
        .get_or_create_user(tenant(), oidc, current.profile)
        .await;

    assert!(matches!(
        result,
        Err(AuthenticationServiceError::Repository(
            UserRepositoryError::IdentityConflict
        ))
    ));
}

#[tokio::test]
async fn inactive_users_cannot_login_or_acquire_a_new_identity() {
    for known_identity in [true, false] {
        let oidc = identity("issuer", "subject");
        let mut inactive = user("a@example.test");
        inactive.status = UserStatus::Inactive;

        let mut transaction = MockUserRepositoryTransaction::new();
        let mut sequence = Sequence::new();

        expect_identity(
            &mut transaction,
            &mut sequence,
            oidc.clone(),
            known_identity.then(|| inactive.clone()),
        );

        if !known_identity {
            expect_email(
                &mut transaction,
                &mut sequence,
                &inactive.profile.email,
                Some(inactive.clone()),
            );
        }

        expect_rollback(&mut transaction, &mut sequence);

        let result = service(vec![transaction])
            .get_or_create_user(tenant(), oidc, inactive.profile)
            .await;

        assert!(matches!(
            result,
            Err(AuthenticationServiceError::InactiveUser)
        ));
    }
}

#[tokio::test]
async fn unknown_identity_requires_verification_before_email_lookup() {
    let oidc = identity("issuer", "subject");

    let mut incoming = profile("a@example.test");
    incoming.email_verified = false;

    let mut transaction = MockUserRepositoryTransaction::new();
    let mut sequence = Sequence::new();

    expect_identity(&mut transaction, &mut sequence, oidc.clone(), None);

    expect_rollback(&mut transaction, &mut sequence);

    let result = service(vec![transaction])
        .get_or_create_user(tenant(), oidc, incoming)
        .await;

    assert!(matches!(
        result,
        Err(AuthenticationServiceError::UnverifiedEmail)
    ));
}

#[tokio::test]
async fn known_identity_keeps_its_email_when_another_user_owns_the_incoming_email() {
    let oidc = identity("issuer", "subject");
    let mut current = user("original@example.test");
    current.profile.email_verified = false;

    let mut other = user("occupied@example.test");
    other.id = Uuid::from_u128(4).into();
    other.status = UserStatus::Inactive;

    let mut incoming = profile("OCCUPIED@example.test");
    incoming.display_name = "Updated".into();

    let mut synced = incoming.clone();
    synced.email = current.profile.email.clone();
    synced.email_verified = current.profile.email_verified;

    let mut transaction = MockUserRepositoryTransaction::new();
    let mut sequence = Sequence::new();

    expect_identity(
        &mut transaction,
        &mut sequence,
        oidc.clone(),
        Some(current.clone()),
    );

    expect_email(
        &mut transaction,
        &mut sequence,
        &incoming.email,
        Some(other),
    );

    let expected = expect_sync(&mut transaction, &mut sequence, &current, synced);

    expect_commit(&mut transaction, &mut sequence);

    let result = service(vec![transaction])
        .get_or_create_user(tenant(), oidc, incoming)
        .await
        .unwrap();

    assert_eq!(result.id, current.id);
    assert_eq!(result.profile, expected.profile);
    assert!(!result.profile.email_verified);
}

#[tokio::test]
async fn known_identity_can_change_email_and_avatar_without_verification() {
    let oidc = identity("issuer", "subject");
    let current = user("old@example.test");

    let mut incoming = profile("new@example.test");
    incoming.email_verified = false;
    incoming.avatar_url = Some("https://example.test/new-avatar".into());

    let mut transaction = MockUserRepositoryTransaction::new();
    let mut sequence = Sequence::new();

    expect_identity(
        &mut transaction,
        &mut sequence,
        oidc.clone(),
        Some(current.clone()),
    );

    expect_email(&mut transaction, &mut sequence, &incoming.email, None);

    let expected = expect_sync(&mut transaction, &mut sequence, &current, incoming.clone());

    expect_commit(&mut transaction, &mut sequence);

    let result = service(vec![transaction])
        .get_or_create_user(tenant(), oidc, incoming)
        .await
        .unwrap();

    assert_eq!(result.id, current.id);
    assert_eq!(result.created_at, current.created_at);
    assert_eq!(result.role, current.role);
    assert_eq!(result.profile, expected.profile);
}

#[tokio::test]
async fn failed_identity_creation_cancels_the_pending_user() {
    let oidc = identity("issuer", "subject");
    let created = user("a@example.test");

    let stored = created.clone();

    let mut transaction = MockUserRepositoryTransaction::new();
    let mut sequence = Sequence::new();

    expect_identity(&mut transaction, &mut sequence, oidc.clone(), None);

    expect_email(
        &mut transaction,
        &mut sequence,
        &created.profile.email,
        None,
    );

    transaction
        .expect_create()
        .with(eq(NewUser::Human(created.profile.clone())))
        .once()
        .in_sequence(&mut sequence)
        .return_once(move |_| Ok(stored));

    transaction
        .expect_create_identity()
        .with(eq(created.id), eq(oidc.clone()))
        .once()
        .in_sequence(&mut sequence)
        .return_once(|_, _| Err(engine_error("identity rejected")));

    expect_rollback(&mut transaction, &mut sequence);

    let result = service(vec![transaction])
        .get_or_create_user(tenant(), oidc, created.profile)
        .await;

    assert!(matches!(
        result,
        Err(AuthenticationServiceError::Repository(
            UserRepositoryError::EngineError(_)
        ))
    ));
}

#[tokio::test]
async fn failed_profile_sync_cancels_the_pending_identity() {
    let oidc = identity("new", "subject");
    let current = user("a@example.test");

    let mut transaction = MockUserRepositoryTransaction::new();
    let mut sequence = Sequence::new();

    expect_identity(&mut transaction, &mut sequence, oidc.clone(), None);

    expect_email(
        &mut transaction,
        &mut sequence,
        &current.profile.email,
        Some(current.clone()),
    );

    expect_link(&mut transaction, &mut sequence, &current, oidc.clone());

    transaction
        .expect_update_profile()
        .with(eq(current.id), eq(current.profile.clone()))
        .once()
        .in_sequence(&mut sequence)
        .return_once(|_, _| Err(engine_error("profile rejected")));

    expect_rollback(&mut transaction, &mut sequence);

    let result = service(vec![transaction])
        .get_or_create_user(tenant(), oidc, current.profile)
        .await;

    assert!(matches!(
        result,
        Err(AuthenticationServiceError::Repository(
            UserRepositoryError::EngineError(_)
        ))
    ));
}

#[tokio::test]
async fn commit_conflict_is_returned_and_the_caller_can_retry_in_a_fresh_transaction() {
    let oidc = identity("issuer", "subject");
    let current = user("a@example.test");
    let mut transactions = Vec::new();

    for conflict in [true, false] {
        let mut transaction = MockUserRepositoryTransaction::new();
        let mut sequence = Sequence::new();

        expect_identity(
            &mut transaction,
            &mut sequence,
            oidc.clone(),
            Some(current.clone()),
        );

        expect_email(
            &mut transaction,
            &mut sequence,
            &current.profile.email,
            Some(current.clone()),
        );

        expect_sync(
            &mut transaction,
            &mut sequence,
            &current,
            current.profile.clone(),
        );

        transaction
            .expect_commit()
            .once()
            .in_sequence(&mut sequence)
            .return_once(move || {
                if conflict {
                    Err(UserRepositoryError::TransactionConflict)
                } else {
                    Ok(())
                }
            });

        transactions.push(transaction);
    }

    let service = service(transactions);

    let first = service
        .get_or_create_user(tenant(), oidc.clone(), current.profile.clone())
        .await;

    assert!(matches!(
        first,
        Err(AuthenticationServiceError::Repository(
            UserRepositoryError::TransactionConflict
        ))
    ));

    let retried = service
        .get_or_create_user(tenant(), oidc, current.profile)
        .await
        .unwrap();

    assert_eq!(retried.id, current.id);
}

#[tokio::test]
async fn begin_failure_is_returned_without_attempting_operations() {
    let mut repository = MockUserRepository::new();

    repository
        .expect_begin_transaction()
        .with(eq(tenant()))
        .once()
        .return_once(|_| Err(engine_error("begin failed")));

    let service = AuthenticationService::new(
        Arc::new(repository),
        Arc::new(MockTenantRepository::new()),
        Arc::new(MockPendingLoginRepository::new()),
        super::test_support::session_tokens(),
    );

    let result = service
        .get_or_create_user(
            tenant(),
            identity("issuer", "subject"),
            profile("a@example.test"),
        )
        .await;

    assert!(matches!(
        result,
        Err(AuthenticationServiceError::Repository(
            UserRepositoryError::EngineError(_)
        ))
    ));
}

#[tokio::test]
async fn lookup_failure_cancels_the_transaction() {
    let oidc = identity("issuer", "subject");

    let mut transaction = MockUserRepositoryTransaction::new();
    let mut sequence = Sequence::new();

    transaction
        .expect_find_by_identity()
        .with(eq(oidc.clone()))
        .once()
        .in_sequence(&mut sequence)
        .return_once(|_| Err(engine_error("lookup failed")));

    expect_rollback(&mut transaction, &mut sequence);

    let result = service(vec![transaction])
        .get_or_create_user(tenant(), oidc, profile("a@example.test"))
        .await;

    assert!(matches!(
        result,
        Err(AuthenticationServiceError::Repository(
            UserRepositoryError::EngineError(_)
        ))
    ));
}

#[tokio::test]
async fn email_conflict_during_creation_is_returned_without_retrying() {
    let oidc = identity("issuer", "subject");

    let incoming = profile("a@example.test");

    let mut transaction = MockUserRepositoryTransaction::new();
    let mut sequence = Sequence::new();

    expect_identity(&mut transaction, &mut sequence, oidc.clone(), None);

    expect_email(&mut transaction, &mut sequence, &incoming.email, None);

    transaction
        .expect_create()
        .with(eq(NewUser::Human(incoming.clone())))
        .once()
        .in_sequence(&mut sequence)
        .return_once(|_| Err(UserRepositoryError::EmailConflict));

    expect_rollback(&mut transaction, &mut sequence);

    let result = service(vec![transaction])
        .get_or_create_user(tenant(), oidc, incoming)
        .await;

    assert!(matches!(
        result,
        Err(AuthenticationServiceError::Repository(
            UserRepositoryError::EmailConflict
        ))
    ));
}

#[tokio::test]
async fn missing_user_after_identity_creation_cancels_the_transaction() {
    let oidc = identity("issuer", "subject");
    let created = user("a@example.test");

    let stored = created.clone();

    let mut transaction = MockUserRepositoryTransaction::new();
    let mut sequence = Sequence::new();

    expect_identity(&mut transaction, &mut sequence, oidc.clone(), None);

    expect_email(
        &mut transaction,
        &mut sequence,
        &created.profile.email,
        None,
    );

    transaction
        .expect_create()
        .with(eq(NewUser::Human(created.profile.clone())))
        .once()
        .in_sequence(&mut sequence)
        .return_once(move |_| Ok(stored));

    expect_link(&mut transaction, &mut sequence, &created, oidc.clone());

    transaction
        .expect_get()
        .with(eq(created.id))
        .once()
        .in_sequence(&mut sequence)
        .return_once(|_| Ok(None));

    expect_rollback(&mut transaction, &mut sequence);

    let result = service(vec![transaction])
        .get_or_create_user(tenant(), oidc, created.profile)
        .await;

    assert!(matches!(
        result,
        Err(AuthenticationServiceError::Repository(
            UserRepositoryError::NotFound
        ))
    ));
}

#[tokio::test]
async fn cancel_failure_preserves_the_original_policy_error() {
    let oidc = identity("issuer", "subject");

    let mut incoming = profile("a@example.test");
    incoming.email_verified = false;

    let mut transaction = MockUserRepositoryTransaction::new();
    let mut sequence = Sequence::new();

    expect_identity(&mut transaction, &mut sequence, oidc.clone(), None);

    transaction
        .expect_rollback()
        .once()
        .in_sequence(&mut sequence)
        .return_once(|| Err(engine_error("cancel failed")));

    let result = service(vec![transaction])
        .get_or_create_user(tenant(), oidc, incoming)
        .await;

    assert!(matches!(
        result,
        Err(AuthenticationServiceError::UnverifiedEmail)
    ));
}

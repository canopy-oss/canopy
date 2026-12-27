use std::{future::Future, time::Duration};

use async_trait::async_trait;
use aws_lc_rs::digest::{SHA256, digest};
use canopy_server_repositories::idempotency::{
    ClaimIdempotencyKey, ClaimOutcome, IdempotencyRepository, IdempotencyRepositoryError,
    IdempotencyResponse, IdempotencyScope, IdempotencyStatus,
};
use chrono::{Duration as ChronoDuration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

mod plugin_transaction;
pub mod tasks;

const DEFAULT_IDEMPOTENCY_TTL: Duration = Duration::from_secs(24 * 60 * 60);
const DEFAULT_IDEMPOTENCY_LEASE_DURATION: Duration = Duration::from_secs(35);

/// Retention and in-flight lease settings for [`IdempotentRequest`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct IdempotencyConfig {
    #[serde(with = "humantime_serde")]
    pub ttl: Duration,
    #[serde(with = "humantime_serde")]
    pub lease_duration: Duration,
}

impl IdempotencyConfig {
    #[must_use]
    pub fn with_ttl(self, ttl: Duration) -> Self {
        Self { ttl, ..self }
    }

    #[must_use]
    pub fn with_lease_duration(self, lease_duration: Duration) -> Self {
        Self {
            lease_duration,
            ..self
        }
    }
}

impl Default for IdempotencyConfig {
    fn default() -> Self {
        Self {
            ttl: DEFAULT_IDEMPOTENCY_TTL,
            lease_duration: DEFAULT_IDEMPOTENCY_LEASE_DURATION,
        }
    }
}

/// Transaction capable of atomically completing a fenced idempotency record on commit.
#[cfg_attr(any(test, feature = "mock"), mockall::automock(type Error = anyhow::Error;))]
#[async_trait]
pub trait IdempotentTransaction: Send {
    type Error: Into<anyhow::Error> + Send + 'static;

    /// Marks the idempotency record completed (fenced by `lease_token`) and commits the transaction.
    ///
    /// Returns `Ok(false)` (after rolling back) if the lease was lost before commit.
    async fn commit_idempotent(
        self,
        scope: &IdempotencyScope,
        lease_token: Uuid,
        response: IdempotencyResponse,
    ) -> Result<bool, Self::Error>;

    /// Rolls back the transaction.
    async fn rollback(self) -> Result<(), Self::Error>;
}

/// Successful transactional execution awaiting fenced commit by [`IdempotentRequest`].
pub struct ExecutedWork<Tx, PostCommit> {
    pub transaction: Tx,
    pub response: Value,
    pub post_commit: PostCommit,
}

/// Failure returned by transactional work inside [`IdempotentRequest::run`].
pub enum WorkError<Tx, E> {
    /// Deterministic application error: roll back `transaction` (if opened), cache `response`, and return `error`.
    Cached {
        transaction: Option<Tx>,
        response: Value,
        error: E,
    },
    /// Transient or infrastructure error: roll back `transaction` (if opened) and release the lease.
    Retryable { transaction: Option<Tx>, error: E },
}

/// Result of running an [`IdempotentRequest`].
#[derive(Debug, PartialEq)]
pub enum IdempotentOutcome<PostCommit> {
    /// Executed freshly and committed; caller should run `post_commit` side effects.
    Executed {
        response: Value,
        post_commit: PostCommit,
    },
    /// Replayed from stored response; caller must not re-run post-commit side effects.
    Replayed(IdempotencyResponse),
}

/// Errors returned by [`IdempotentRequest::run`].
#[derive(Debug, thiserror::Error)]
pub enum IdempotentExecutionError<E> {
    #[error("an operation with this idempotency key is already in progress")]
    Conflict,
    #[error("idempotency key was already used with a different request payload")]
    PayloadMismatch,
    #[error("idempotency storage error: {0}")]
    Storage(#[source] anyhow::Error),
    #[error(transparent)]
    Work(E),
}

impl<E> From<IdempotencyRepositoryError> for IdempotentExecutionError<E> {
    fn from(value: IdempotencyRepositoryError) -> Self {
        match value {
            IdempotencyRepositoryError::TransactionConflict => Self::Conflict,
            other => Self::Storage(other.into()),
        }
    }
}

/// Two-phase idempotent executor backed by an [`IdempotencyRepository`].
pub struct IdempotentRequest<'a> {
    repository: &'a dyn IdempotencyRepository,
    scope: &'a IdempotencyScope,
    request_hash: Result<Vec<u8>, serde_json::Error>,
    config: IdempotencyConfig,
}

impl<'a> IdempotentRequest<'a> {
    /// Creates an [`IdempotentRequest`] for `scope` and the canonical JSON fingerprint of `request`.
    pub fn new(
        repository: &'a dyn IdempotencyRepository,
        scope: &'a IdempotencyScope,
        request: &impl Serialize,
        config: IdempotencyConfig,
    ) -> Self {
        let request_hash = compute_request_hash(request);

        Self {
            repository,
            scope,
            request_hash,
            config,
        }
    }

    /// Claims or replays the idempotency record, running `work` only when an active lease is acquired.
    #[tracing::instrument(
        skip_all,
        level = "debug",
        fields(
            tenant_id = %self.scope.tenant_id,
            instance_id = %self.scope.plugin_instance_id,
        )
    )]
    pub async fn run<Tx, PostCommit, E, F, Fut>(
        self,
        work: F,
    ) -> Result<IdempotentOutcome<PostCommit>, IdempotentExecutionError<E>>
    where
        Tx: IdempotentTransaction,
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<ExecutedWork<Tx, PostCommit>, WorkError<Tx, E>>>,
    {
        let lease_token = match self.acquire_lease().await? {
            AcquireResult::Acquired(token) => token,
            AcquireResult::Replayed(response) => {
                tracing::debug!("replayed cached idempotent response");

                return Ok(IdempotentOutcome::Replayed(response));
            }
        };

        match work().await {
            Ok(executed) => {
                let committed = match executed
                    .transaction
                    .commit_idempotent(
                        self.scope,
                        lease_token,
                        IdempotencyResponse::Ok(executed.response.clone()),
                    )
                    .await
                {
                    Ok(committed) => committed,
                    Err(error) => {
                        self.release_best_effort(lease_token).await;

                        return Err(IdempotentExecutionError::Storage(error.into()));
                    }
                };

                if !committed {
                    return Err(IdempotentExecutionError::Conflict);
                }

                Ok(IdempotentOutcome::Executed {
                    response: executed.response,
                    post_commit: executed.post_commit,
                })
            }
            Err(WorkError::Cached {
                transaction,
                response,
                error,
            }) => {
                rollback_best_effort(transaction).await;

                if let Err(storage_error) = self
                    .repository
                    .complete(
                        self.scope,
                        lease_token,
                        IdempotencyResponse::Error(response),
                    )
                    .await
                {
                    tracing::warn!(%storage_error, "failed to persist cached error on idempotency key");
                }

                Err(IdempotentExecutionError::Work(error))
            }
            Err(WorkError::Retryable { transaction, error }) => {
                rollback_best_effort(transaction).await;
                self.release_best_effort(lease_token).await;

                Err(IdempotentExecutionError::Work(error))
            }
        }
    }

    async fn acquire_lease<E>(&self) -> Result<AcquireResult, IdempotentExecutionError<E>> {
        let request_hash = self
            .request_hash
            .as_ref()
            .map_err(|error| IdempotentExecutionError::Storage(anyhow::anyhow!("{error}")))?;

        let now = Utc::now();

        let lease_duration = ChronoDuration::from_std(self.config.lease_duration)
            .map_err(|error| IdempotentExecutionError::Storage(error.into()))?;

        let ttl = ChronoDuration::from_std(self.config.ttl)
            .map_err(|error| IdempotentExecutionError::Storage(error.into()))?;

        let locked_until = now + lease_duration;
        let expires_at = now + ttl;
        let lease_token = Uuid::new_v4();

        let outcome = self
            .repository
            .claim(ClaimIdempotencyKey {
                scope: self.scope.clone(),
                request_hash: request_hash.clone(),
                lease_token,
                locked_until,
                created_at: now,
                expires_at,
            })
            .await?;

        match outcome {
            ClaimOutcome::Acquired => Ok(AcquireResult::Acquired(lease_token)),
            ClaimOutcome::Existing(record) => {
                if record.request_hash.as_slice() != request_hash.as_slice() {
                    return Err(IdempotentExecutionError::PayloadMismatch);
                }

                match record.status {
                    IdempotencyStatus::Completed(response) => Ok(AcquireResult::Replayed(response)),
                    IdempotencyStatus::Processing {
                        locked_until: existing_locked_until,
                        ..
                    } => {
                        if existing_locked_until > now {
                            return Err(IdempotentExecutionError::Conflict);
                        }

                        let reclaimed = self
                            .repository
                            .reclaim(self.scope, now, lease_token, locked_until, expires_at)
                            .await?;

                        if reclaimed {
                            Ok(AcquireResult::Acquired(lease_token))
                        } else {
                            Err(IdempotentExecutionError::Conflict)
                        }
                    }
                }
            }
        }
    }

    async fn release_best_effort(&self, lease_token: Uuid) {
        if let Err(error) = self.repository.release(self.scope, lease_token).await {
            tracing::warn!(%error, "failed to release in-flight idempotency key");
        }
    }
}

enum AcquireResult {
    Acquired(Uuid),
    Replayed(IdempotencyResponse),
}

async fn rollback_best_effort<Tx: IdempotentTransaction>(transaction: Option<Tx>) {
    if let Some(tx) = transaction
        && let Err(error) = tx.rollback().await
    {
        let error: anyhow::Error = error.into();

        tracing::warn!(%error, "failed to roll back idempotent transaction");
    }
}

/// Computes a deterministic SHA-256 fingerprint for any serializable request with sorted JSON object keys.
pub(crate) fn compute_request_hash(request: &impl Serialize) -> Result<Vec<u8>, serde_json::Error> {
    let mut value = serde_json::to_value(request)?;

    value.sort_all_objects();

    let bytes = serde_json::to_vec(&value)?;

    Ok(digest(&SHA256, &bytes).as_ref().to_vec())
}

#[cfg(test)]
mod tests {
    use canopy_protocol::{PluginInstanceId, TenantId, UserId};
    use canopy_server_repositories::idempotency::{
        IdempotencyKey, IdempotencyRecord, MockIdempotencyRepository,
    };
    use serde_json::json;

    use super::*;

    fn sample_scope() -> IdempotencyScope {
        IdempotencyScope {
            tenant_id: TenantId::from(Uuid::from_u128(1)),
            user_id: UserId::from(Uuid::from_u128(2)),
            plugin_instance_id: PluginInstanceId::from(Uuid::from_u128(3)),
            key: IdempotencyKey::try_from("req-1").unwrap(),
        }
    }

    #[test]
    fn canonical_hash_is_order_independent_for_objects_and_distinguishes_requests() {
        let a = compute_request_hash(&json!({
            "function": "create",
            "data": { "b": 2, "a": { "y": true, "x": 1 } },
        }))
        .unwrap();

        let b = compute_request_hash(&json!({
            "data": { "a": { "x": 1, "y": true }, "b": 2 },
            "function": "create",
        }))
        .unwrap();

        let different = compute_request_hash(&json!({
            "function": "update",
            "data": { "a": { "x": 1, "y": true }, "b": 2 },
        }))
        .unwrap();

        assert_eq!(a, b);
        assert_ne!(a, different);
    }

    #[tokio::test]
    async fn acquired_key_executes_work_and_commits_idempotently() {
        let mut repo = MockIdempotencyRepository::new();

        repo.expect_claim()
            .once()
            .returning(|_| Ok(ClaimOutcome::Acquired));

        let mut tx = MockIdempotentTransaction::new();

        tx.expect_commit_idempotent()
            .once()
            .withf(|scope, _, response| {
                scope == &sample_scope()
                    && response == &IdempotencyResponse::Ok(json!({ "created": true }))
            })
            .returning(|_, _, _| Ok(true));

        let scope = sample_scope();

        let outcome = IdempotentRequest::new(
            &repo,
            &scope,
            &json!({ "function": "create", "data": { "title": "hi" } }),
            IdempotencyConfig::default(),
        )
        .run(|| async move {
            Ok::<_, WorkError<MockIdempotentTransaction, &'static str>>(ExecutedWork {
                transaction: tx,
                response: json!({ "created": true }),
                post_commit: "side-effect",
            })
        })
        .await
        .unwrap();

        assert_eq!(
            outcome,
            IdempotentOutcome::Executed {
                response: json!({ "created": true }),
                post_commit: "side-effect",
            }
        );
    }

    #[tokio::test]
    async fn replays_completed_ok_and_error_without_running_work() {
        let request = json!({ "function": "create", "data": { "title": "hi" } });
        let hash = compute_request_hash(&request).unwrap();
        let now = Utc::now();

        let mut repo = MockIdempotencyRepository::new();
        let hash_ok = hash.clone();

        repo.expect_claim().once().returning(move |_| {
            Ok(ClaimOutcome::Existing(IdempotencyRecord {
                scope: sample_scope(),
                request_hash: hash_ok.clone(),
                status: IdempotencyStatus::Completed(IdempotencyResponse::Ok(
                    json!({ "cached": 1 }),
                )),
                created_at: now,
                expires_at: now + ChronoDuration::hours(1),
            }))
        });

        let scope = sample_scope();

        let replayed =
            IdempotentRequest::new(&repo, &scope, &request, IdempotencyConfig::default())
                .run::<MockIdempotentTransaction, (), (), _, _>(|| async move { unreachable!() })
                .await
                .unwrap();

        assert_eq!(
            replayed,
            IdempotentOutcome::Replayed(IdempotencyResponse::Ok(json!({ "cached": 1 })))
        );

        let mut err_repo = MockIdempotencyRepository::new();

        err_repo.expect_claim().once().returning(move |_| {
            Ok(ClaimOutcome::Existing(IdempotencyRecord {
                scope: sample_scope(),
                request_hash: hash.clone(),
                status: IdempotencyStatus::Completed(IdempotencyResponse::Error(
                    json!({ "code": "not_found", "message": "missing" }),
                )),
                created_at: now,
                expires_at: now + ChronoDuration::hours(1),
            }))
        });

        let replayed_err =
            IdempotentRequest::new(&err_repo, &scope, &request, IdempotencyConfig::default())
                .run::<MockIdempotentTransaction, (), (), _, _>(|| async move { unreachable!() })
                .await
                .unwrap();

        assert_eq!(
            replayed_err,
            IdempotentOutcome::Replayed(IdempotencyResponse::Error(
                json!({ "code": "not_found", "message": "missing" }),
            ))
        );
    }

    #[tokio::test]
    async fn rejects_payload_mismatch_and_active_in_flight_conflict() {
        let now = Utc::now();

        let mut mismatch_repo = MockIdempotencyRepository::new();

        mismatch_repo.expect_claim().once().returning(move |_| {
            Ok(ClaimOutcome::Existing(IdempotencyRecord {
                scope: sample_scope(),
                request_hash: compute_request_hash(&json!({ "title": "other" })).unwrap(),
                status: IdempotencyStatus::Completed(IdempotencyResponse::Ok(json!({}))),
                created_at: now,
                expires_at: now + ChronoDuration::hours(1),
            }))
        });

        let scope = sample_scope();

        let err = IdempotentRequest::new(
            &mismatch_repo,
            &scope,
            &json!({ "title": "hi" }),
            IdempotencyConfig::default(),
        )
        .run::<MockIdempotentTransaction, (), (), _, _>(|| async move { unreachable!() })
        .await
        .unwrap_err();

        assert!(matches!(err, IdempotentExecutionError::PayloadMismatch));

        let payload = json!({ "title": "hi" });
        let hash = compute_request_hash(&payload).unwrap();

        let mut conflict_repo = MockIdempotencyRepository::new();

        conflict_repo.expect_claim().once().returning(move |_| {
            Ok(ClaimOutcome::Existing(IdempotencyRecord {
                scope: sample_scope(),
                request_hash: hash.clone(),
                status: IdempotencyStatus::Processing {
                    lease_token: Uuid::new_v4(),
                    locked_until: now + ChronoDuration::seconds(30),
                },
                created_at: now,
                expires_at: now + ChronoDuration::hours(1),
            }))
        });

        let err = IdempotentRequest::new(
            &conflict_repo,
            &scope,
            &payload,
            IdempotencyConfig::default(),
        )
        .run::<MockIdempotentTransaction, (), (), _, _>(|| async move { unreachable!() })
        .await
        .unwrap_err();

        assert!(matches!(err, IdempotentExecutionError::Conflict));
    }

    #[tokio::test]
    async fn reclaims_expired_processing_lease_and_handles_lost_reclaim_race() {
        let payload = json!({ "title": "hi" });
        let hash = compute_request_hash(&payload).unwrap();
        let now = Utc::now();

        let mut won_repo = MockIdempotencyRepository::new();
        let hash_won = hash.clone();

        won_repo.expect_claim().once().returning(move |_| {
            Ok(ClaimOutcome::Existing(IdempotencyRecord {
                scope: sample_scope(),
                request_hash: hash_won.clone(),
                status: IdempotencyStatus::Processing {
                    lease_token: Uuid::new_v4(),
                    locked_until: now - ChronoDuration::seconds(5),
                },
                created_at: now - ChronoDuration::seconds(60),
                expires_at: now + ChronoDuration::hours(1),
            }))
        });

        won_repo
            .expect_reclaim()
            .once()
            .returning(|_, _, _, _, _| Ok(true));

        let mut tx = MockIdempotentTransaction::new();
        tx.expect_commit_idempotent()
            .once()
            .returning(|_, _, _| Ok(true));

        let scope = sample_scope();

        let outcome =
            IdempotentRequest::new(&won_repo, &scope, &payload, IdempotencyConfig::default())
                .run(|| async move {
                    Ok::<_, WorkError<MockIdempotentTransaction, ()>>(ExecutedWork {
                        transaction: tx,
                        response: json!({ "recovered": true }),
                        post_commit: (),
                    })
                })
                .await
                .unwrap();

        assert_eq!(
            outcome,
            IdempotentOutcome::Executed {
                response: json!({ "recovered": true }),
                post_commit: (),
            }
        );

        let mut lost_repo = MockIdempotencyRepository::new();

        lost_repo.expect_claim().once().returning(move |_| {
            Ok(ClaimOutcome::Existing(IdempotencyRecord {
                scope: sample_scope(),
                request_hash: hash.clone(),
                status: IdempotencyStatus::Processing {
                    lease_token: Uuid::new_v4(),
                    locked_until: now - ChronoDuration::seconds(5),
                },
                created_at: now - ChronoDuration::seconds(60),
                expires_at: now + ChronoDuration::hours(1),
            }))
        });

        lost_repo
            .expect_reclaim()
            .once()
            .returning(|_, _, _, _, _| Ok(false));

        let err =
            IdempotentRequest::new(&lost_repo, &scope, &payload, IdempotencyConfig::default())
                .run::<MockIdempotentTransaction, (), (), _, _>(|| async move { unreachable!() })
                .await
                .unwrap_err();

        assert!(matches!(err, IdempotentExecutionError::Conflict));
    }

    #[tokio::test]
    async fn rolls_back_before_caching_plugin_error_and_releases_on_retryable_error() {
        let mut cached_repo = MockIdempotencyRepository::new();

        cached_repo
            .expect_claim()
            .once()
            .returning(|_| Ok(ClaimOutcome::Acquired));

        cached_repo
            .expect_complete()
            .once()
            .withf(|scope, _, response| {
                scope == &sample_scope()
                    && response
                        == &IdempotencyResponse::Error(
                            json!({ "code": "invalid_argument", "message": "bad input" }),
                        )
            })
            .returning(|_, _, _| Ok(true));

        let mut cached_tx = MockIdempotentTransaction::new();
        cached_tx.expect_rollback().once().returning(|| Ok(()));

        let scope = sample_scope();

        let err = IdempotentRequest::new(
            &cached_repo,
            &scope,
            &json!({}),
            IdempotencyConfig::default(),
        )
        .run(|| async move {
            Err::<ExecutedWork<MockIdempotentTransaction, ()>, _>(WorkError::Cached {
                transaction: Some(cached_tx),
                response: json!({ "code": "invalid_argument", "message": "bad input" }),
                error: "bad input",
            })
        })
        .await
        .unwrap_err();

        assert!(matches!(err, IdempotentExecutionError::Work("bad input")));

        let mut retryable_repo = MockIdempotencyRepository::new();

        retryable_repo
            .expect_claim()
            .once()
            .returning(|_| Ok(ClaimOutcome::Acquired));

        retryable_repo
            .expect_release()
            .once()
            .returning(|_, _| Ok(true));

        let mut retryable_tx = MockIdempotentTransaction::new();
        retryable_tx.expect_rollback().once().returning(|| Ok(()));

        let err = IdempotentRequest::new(
            &retryable_repo,
            &scope,
            &json!({}),
            IdempotencyConfig::default(),
        )
        .run(|| async move {
            Err::<ExecutedWork<MockIdempotentTransaction, ()>, _>(WorkError::Retryable {
                transaction: Some(retryable_tx),
                error: "timeout",
            })
        })
        .await
        .unwrap_err();

        assert!(matches!(err, IdempotentExecutionError::Work("timeout")));
    }

    #[tokio::test]
    async fn lost_lease_during_commit_returns_conflict() {
        let mut repo = MockIdempotencyRepository::new();

        repo.expect_claim()
            .once()
            .returning(|_| Ok(ClaimOutcome::Acquired));

        let mut tx = MockIdempotentTransaction::new();

        tx.expect_commit_idempotent()
            .once()
            .returning(|_, _, _| Ok(false));

        let scope = sample_scope();

        let err = IdempotentRequest::new(&repo, &scope, &json!({}), IdempotencyConfig::default())
            .run(|| async move {
                Ok::<_, WorkError<MockIdempotentTransaction, ()>>(ExecutedWork {
                    transaction: tx,
                    response: json!({ "ok": true }),
                    post_commit: (),
                })
            })
            .await
            .unwrap_err();

        assert!(matches!(err, IdempotentExecutionError::Conflict));
    }
}

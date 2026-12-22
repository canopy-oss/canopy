use async_trait::async_trait;
use canopy_server_repositories::idempotency::{
    ClaimIdempotencyKey, ClaimOutcome, IdempotencyRepository, IdempotencyRepositoryError as Error,
    IdempotencyResponse, IdempotencyScope,
};
use chrono::{DateTime, Utc};
use sea_orm::DatabaseConnection;
use uuid::Uuid;

pub(crate) mod queries;

#[derive(Clone)]
pub struct SeaOrmIdempotencyRepository {
    db: DatabaseConnection,
}

impl SeaOrmIdempotencyRepository {
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }
}

#[async_trait]
impl IdempotencyRepository for SeaOrmIdempotencyRepository {
    async fn claim(&self, claim: ClaimIdempotencyKey) -> Result<ClaimOutcome, Error> {
        queries::claim(&self.db, claim).await
    }

    async fn reclaim(
        &self,
        scope: &IdempotencyScope,
        now: DateTime<Utc>,
        lease_token: Uuid,
        locked_until: DateTime<Utc>,
        expires_at: DateTime<Utc>,
    ) -> Result<bool, Error> {
        queries::reclaim(&self.db, scope, now, lease_token, locked_until, expires_at).await
    }

    async fn complete(
        &self,
        scope: &IdempotencyScope,
        lease_token: Uuid,
        response: IdempotencyResponse,
    ) -> Result<bool, Error> {
        queries::complete(&self.db, scope, lease_token, response).await
    }

    async fn release(&self, scope: &IdempotencyScope, lease_token: Uuid) -> Result<bool, Error> {
        queries::release(&self.db, scope, lease_token).await
    }

    async fn delete_expired(&self, before: DateTime<Utc>, limit: u64) -> Result<u64, Error> {
        queries::delete_expired(&self.db, before, limit).await
    }
}

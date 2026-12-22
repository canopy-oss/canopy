use async_trait::async_trait;
use canopy_server_repositories::{
    idempotency::{IdempotencyResponse, IdempotencyScope},
    plugin::{PluginRepositoryError, PluginRepositoryTransaction},
};
use uuid::Uuid;

use super::IdempotentTransaction;

#[async_trait]
impl<'a> IdempotentTransaction for Box<dyn PluginRepositoryTransaction + 'a> {
    type Error = PluginRepositoryError;

    async fn commit_idempotent(
        mut self,
        scope: &IdempotencyScope,
        lease_token: Uuid,
        response: IdempotencyResponse,
    ) -> Result<bool, Self::Error> {
        let completed = self
            .complete_idempotency_key(scope, lease_token, response)
            .await?;

        if !completed {
            if let Err(rollback_error) = self.rollback().await {
                tracing::warn!(%rollback_error, "failed to roll back fenced plugin transaction");
            }

            return Ok(false);
        }

        self.commit().await?;

        Ok(true)
    }

    async fn rollback(self) -> Result<(), Self::Error> {
        PluginRepositoryTransaction::rollback(self).await
    }
}

use async_trait::async_trait;
use canopy_server_repositories::{
    oauth::{
        OAuthAccessToken, OAuthAuthorizationCode, OAuthGrant, OAuthGrantId, OAuthRefreshToken,
        OAuthRepository, OAuthRepositoryError as Error, OAuthRepositoryTransaction,
        PendingOAuthAuthorization,
    },
    tenant::TenantId,
    users::UserId,
};
use chrono::{DateTime, Utc};
use sea_orm::{DatabaseConnection, DatabaseTransaction};
use uuid::Uuid;

use crate::connection::begin_transaction;

mod queries;

pub struct SeaOrmOAuthRepository {
    db: DatabaseConnection,
}

impl SeaOrmOAuthRepository {
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }
}

#[async_trait]
impl OAuthRepository for SeaOrmOAuthRepository {
    async fn create_pending_authorization(
        &self,
        pending: PendingOAuthAuthorization,
    ) -> Result<PendingOAuthAuthorization, Error> {
        queries::create_pending_authorization(&self.db, pending).await
    }

    async fn get_pending_authorization(
        &self,
        id: Uuid,
    ) -> Result<Option<PendingOAuthAuthorization>, Error> {
        queries::get_pending_authorization(&self.db, id).await
    }

    async fn bind_pending_authorization_account(
        &self,
        id: Uuid,
        tenant_id: TenantId,
        user_id: UserId,
        session_id: Uuid,
    ) -> Result<bool, Error> {
        queries::bind_pending_authorization_account(&self.db, id, tenant_id, user_id, session_id)
            .await
    }

    async fn delete_pending_authorization(
        &self,
        id: Uuid,
    ) -> Result<Option<PendingOAuthAuthorization>, Error> {
        queries::delete_pending_authorization(&self.db, id).await
    }

    async fn delete_expired_pending_authorizations(
        &self,
        before: DateTime<Utc>,
    ) -> Result<u64, Error> {
        queries::delete_expired_pending_authorizations(&self.db, before).await
    }

    async fn create_authorization_code(
        &self,
        code: OAuthAuthorizationCode,
    ) -> Result<OAuthAuthorizationCode, Error> {
        queries::create_authorization_code(&self.db, code).await
    }

    async fn find_authorization_code(
        &self,
        code_hash: &str,
    ) -> Result<Option<OAuthAuthorizationCode>, Error> {
        queries::find_authorization_code(&self.db, code_hash).await
    }

    async fn delete_expired_unredeemed_codes(&self, before: DateTime<Utc>) -> Result<u64, Error> {
        queries::delete_expired_unredeemed_codes(&self.db, before).await
    }

    async fn find_access_token_by_hash(
        &self,
        token_hash: &str,
    ) -> Result<Option<(OAuthAccessToken, OAuthGrant)>, Error> {
        queries::find_access_token_by_hash(&self.db, token_hash).await
    }

    async fn find_refresh_token_by_hash(
        &self,
        token_hash: &str,
    ) -> Result<Option<(OAuthRefreshToken, OAuthGrant)>, Error> {
        queries::find_refresh_token_by_hash(&self.db, token_hash).await
    }

    async fn touch_grant_last_used_if_stale(
        &self,
        grant_id: OAuthGrantId,
        now: DateTime<Utc>,
        stale_before: DateTime<Utc>,
    ) -> Result<(), Error> {
        queries::touch_grant_last_used_if_stale(&self.db, grant_id, now, stale_before).await
    }

    async fn list_active_grants(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
    ) -> Result<Vec<OAuthGrant>, Error> {
        queries::list_active_grants(&self.db, tenant_id, user_id).await
    }

    async fn revoke_user_grant(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
        grant_id: OAuthGrantId,
        revoked_at: DateTime<Utc>,
    ) -> Result<bool, Error> {
        queries::revoke_user_grant(&self.db, tenant_id, user_id, grant_id, revoked_at).await
    }

    async fn begin_transaction(&self) -> Result<Box<dyn OAuthRepositoryTransaction>, Error> {
        let transaction = begin_transaction(&self.db)
            .await
            .map_err(|e| Error::EngineError(e.into()))?;

        Ok(Box::new(SeaOrmOAuthTransaction { transaction }))
    }
}

struct SeaOrmOAuthTransaction {
    transaction: DatabaseTransaction,
}

#[async_trait]
impl OAuthRepositoryTransaction for SeaOrmOAuthTransaction {
    async fn find_authorization_code(
        &mut self,
        code_hash: &str,
    ) -> Result<Option<OAuthAuthorizationCode>, Error> {
        queries::find_authorization_code(&self.transaction, code_hash).await
    }

    async fn mark_authorization_code_redeemed(
        &mut self,
        code_hash: &str,
        redeemed_at: DateTime<Utc>,
        grant_id: OAuthGrantId,
    ) -> Result<bool, Error> {
        queries::mark_authorization_code_redeemed(
            &self.transaction,
            code_hash,
            redeemed_at,
            grant_id,
        )
        .await
    }

    async fn create_grant(&mut self, grant: OAuthGrant) -> Result<OAuthGrant, Error> {
        queries::create_grant(&self.transaction, grant).await
    }

    async fn create_access_token(
        &mut self,
        token: OAuthAccessToken,
    ) -> Result<OAuthAccessToken, Error> {
        queries::create_access_token(&self.transaction, token).await
    }

    async fn create_refresh_token(
        &mut self,
        token: OAuthRefreshToken,
    ) -> Result<OAuthRefreshToken, Error> {
        queries::create_refresh_token(&self.transaction, token).await
    }

    async fn find_access_token_by_hash(
        &mut self,
        token_hash: &str,
    ) -> Result<Option<(OAuthAccessToken, OAuthGrant)>, Error> {
        queries::find_access_token_by_hash(&self.transaction, token_hash).await
    }

    async fn find_refresh_token_by_hash(
        &mut self,
        token_hash: &str,
    ) -> Result<Option<(OAuthRefreshToken, OAuthGrant)>, Error> {
        queries::find_refresh_token_by_hash(&self.transaction, token_hash).await
    }

    async fn mark_refresh_token_used(
        &mut self,
        token_id: Uuid,
        used_at: DateTime<Utc>,
    ) -> Result<bool, Error> {
        queries::mark_refresh_token_used(&self.transaction, token_id, used_at).await
    }

    async fn revoke_grant(
        &mut self,
        grant_id: OAuthGrantId,
        revoked_at: DateTime<Utc>,
    ) -> Result<bool, Error> {
        queries::revoke_grant(&self.transaction, grant_id, revoked_at).await
    }

    async fn touch_grant_last_used(
        &mut self,
        grant_id: OAuthGrantId,
        used_at: DateTime<Utc>,
    ) -> Result<(), Error> {
        queries::touch_grant_last_used(&self.transaction, grant_id, used_at).await
    }

    async fn commit(self: Box<Self>) -> Result<(), Error> {
        self.transaction
            .commit()
            .await
            .map_err(|e| Error::EngineError(e.into()))
    }

    async fn rollback(self: Box<Self>) -> Result<(), Error> {
        self.transaction
            .rollback()
            .await
            .map_err(|e| Error::EngineError(e.into()))
    }
}

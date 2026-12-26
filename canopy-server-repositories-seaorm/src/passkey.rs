use async_trait::async_trait;
use canopy_server_repositories::{passkey::*, tenant::TenantId, users::UserId};
use chrono::{DateTime, Utc};
use sea_orm::{DatabaseConnection, DatabaseTransaction};

use crate::{connection::begin_transaction, error::passkey_error};

mod queries;

pub struct SeaOrmPasskeyRepository {
    db: DatabaseConnection,
}

impl SeaOrmPasskeyRepository {
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }
}

#[async_trait]
impl PasskeyRepository for SeaOrmPasskeyRepository {
    async fn create_passkey(
        &self,
        passkey: NewUserPasskey,
    ) -> Result<UserPasskey, PasskeyRepositoryError> {
        queries::create_passkey(&self.db, passkey).await
    }

    async fn list_passkeys_for_tenant(
        &self,
        tenant_id: TenantId,
    ) -> Result<Vec<UserPasskey>, PasskeyRepositoryError> {
        queries::list_passkeys_for_tenant(&self.db, tenant_id).await
    }

    async fn list_passkeys_for_user(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
    ) -> Result<Vec<UserPasskey>, PasskeyRepositoryError> {
        queries::list_passkeys_for_user(&self.db, tenant_id, user_id).await
    }

    async fn find_passkey_by_credential_id(
        &self,
        tenant_id: TenantId,
        credential_id: &[u8],
    ) -> Result<Option<UserPasskey>, PasskeyRepositoryError> {
        queries::find_passkey_by_credential_id(&self.db, tenant_id, credential_id).await
    }

    async fn update_passkey(
        &self,
        tenant_id: TenantId,
        id: PasskeyId,
        passkey_json: serde_json::Value,
        last_used_at: DateTime<Utc>,
    ) -> Result<UserPasskey, PasskeyRepositoryError> {
        queries::update_passkey(&self.db, tenant_id, id, passkey_json, last_used_at).await
    }

    async fn delete_passkey(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
        id: PasskeyId,
    ) -> Result<bool, PasskeyRepositoryError> {
        queries::delete_passkey(&self.db, tenant_id, user_id, id).await
    }

    async fn create_setup_token(
        &self,
        token: NewPasskeySetupToken,
    ) -> Result<PasskeySetupToken, PasskeyRepositoryError> {
        queries::create_setup_token(&self.db, token).await
    }

    async fn get_setup_token_by_hash(
        &self,
        token_hash: &[u8],
    ) -> Result<Option<PasskeySetupToken>, PasskeyRepositoryError> {
        queries::get_setup_token_by_hash(&self.db, token_hash).await
    }

    async fn consume_setup_token(
        &self,
        id: PasskeySetupTokenId,
        consumed_at: DateTime<Utc>,
    ) -> Result<bool, PasskeyRepositoryError> {
        queries::consume_setup_token(&self.db, id, consumed_at).await
    }

    async fn delete_expired_setup_tokens(
        &self,
        before: DateTime<Utc>,
    ) -> Result<u64, PasskeyRepositoryError> {
        queries::delete_expired_setup_tokens(&self.db, before).await
    }

    async fn begin_transaction(
        &self,
    ) -> Result<Box<dyn PasskeyRepositoryTransaction>, PasskeyRepositoryError> {
        let tx = begin_transaction(&self.db).await.map_err(passkey_error)?;

        Ok(Box::new(SeaOrmPasskeyTransaction { tx }))
    }
}

struct SeaOrmPasskeyTransaction {
    tx: DatabaseTransaction,
}

#[async_trait]
impl PasskeyRepositoryTransaction for SeaOrmPasskeyTransaction {
    async fn create_passkey(
        &mut self,
        passkey: NewUserPasskey,
    ) -> Result<UserPasskey, PasskeyRepositoryError> {
        queries::create_passkey(&self.tx, passkey).await
    }

    async fn consume_setup_token(
        &mut self,
        id: PasskeySetupTokenId,
        consumed_at: DateTime<Utc>,
    ) -> Result<bool, PasskeyRepositoryError> {
        queries::consume_setup_token(&self.tx, id, consumed_at).await
    }

    async fn commit(self: Box<Self>) -> Result<(), PasskeyRepositoryError> {
        self.tx.commit().await.map_err(passkey_error)?;

        Ok(())
    }

    async fn rollback(self: Box<Self>) -> Result<(), PasskeyRepositoryError> {
        self.tx.rollback().await.map_err(passkey_error)?;

        Ok(())
    }
}

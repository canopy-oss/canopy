use std::num::NonZeroU16;

use async_trait::async_trait;
use canopy_server_repositories::{tenant::TenantId, users::*};
use chrono::{DateTime, Utc};
use sea_orm::{DatabaseConnection, DatabaseTransaction, TransactionTrait};

use crate::{connection::begin_transaction, error::user_error};

mod api_tokens;
pub(crate) mod queries;

const DEFAULT_MAX_PAGE_SIZE: NonZeroU16 = NonZeroU16::new(100).unwrap();

pub struct SeaOrmUserRepository {
    db: DatabaseConnection,
    max_page_size: NonZeroU16,
}

impl SeaOrmUserRepository {
    pub fn new(db: DatabaseConnection) -> Self {
        Self {
            db,
            max_page_size: DEFAULT_MAX_PAGE_SIZE,
        }
    }

    pub fn with_max_page_size(mut self, max_page_size: NonZeroU16) -> Self {
        self.max_page_size = max_page_size;

        self
    }
}

#[async_trait]
impl UserRepository for SeaOrmUserRepository {
    async fn create(
        &self,
        tenant_id: TenantId,
        user: NewUser,
    ) -> Result<User, UserRepositoryError> {
        queries::create(&self.db, tenant_id, user).await
    }

    async fn get(
        &self,
        tenant_id: TenantId,
        id: UserId,
    ) -> Result<Option<User>, UserRepositoryError> {
        queries::get(&self.db, tenant_id, id).await
    }

    async fn list(
        &self,
        tenant_id: TenantId,
        kind: Option<UserKind>,
    ) -> Result<Vec<User>, UserRepositoryError> {
        queries::list(&self.db, tenant_id, kind).await
    }

    async fn query(
        &self,
        tenant_id: TenantId,
        query: UserQuery,
    ) -> Result<UserPage, UserRepositoryError> {
        queries::query(&self.db, tenant_id, query, self.max_page_size).await
    }

    async fn find_by_identity(
        &self,
        tenant_id: TenantId,
        identity: &OIDCInfo,
    ) -> Result<Option<User>, UserRepositoryError> {
        queries::find_by_identity(&self.db, tenant_id, identity).await
    }

    async fn find_by_email(
        &self,
        tenant_id: TenantId,
        email: &str,
    ) -> Result<Option<User>, UserRepositoryError> {
        queries::find_by_email(&self.db, tenant_id, email).await
    }

    async fn create_identity(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
        identity: OIDCInfo,
    ) -> Result<UserIdentity, UserRepositoryError> {
        let transaction = self.db.begin().await.map_err(user_error)?;

        let result = queries::create_identity(&transaction, tenant_id, user_id, identity).await?;

        transaction.commit().await.map_err(user_error)?;

        Ok(result)
    }

    async fn update(
        &self,
        tenant_id: TenantId,
        id: UserId,
        patch: UserPatch,
    ) -> Result<User, UserRepositoryError> {
        queries::update(&self.db, tenant_id, id, patch).await
    }

    async fn delete(
        &self,
        tenant_id: TenantId,
        id: UserId,
    ) -> Result<Option<User>, UserRepositoryError> {
        queries::delete(&self.db, tenant_id, id).await
    }

    async fn create_api_token(&self, token: ApiToken) -> Result<ApiToken, UserRepositoryError> {
        api_tokens::create(&self.db, token).await
    }

    async fn find_api_token_by_hash(
        &self,
        token_hash: &[u8],
    ) -> Result<Option<ApiToken>, UserRepositoryError> {
        api_tokens::find_by_hash(&self.db, token_hash).await
    }

    async fn list_api_tokens(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
    ) -> Result<Vec<ApiToken>, UserRepositoryError> {
        api_tokens::list_for_user(&self.db, tenant_id, user_id).await
    }

    async fn revoke_api_token(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
        id: ApiTokenId,
        at: DateTime<Utc>,
    ) -> Result<bool, UserRepositoryError> {
        api_tokens::revoke(&self.db, tenant_id, user_id, id, at).await
    }

    async fn touch_api_token_last_used(
        &self,
        tenant_id: TenantId,
        id: ApiTokenId,
        at: DateTime<Utc>,
    ) -> Result<(), UserRepositoryError> {
        api_tokens::touch_last_used(&self.db, tenant_id, id, at).await
    }

    async fn begin_transaction(
        &self,
        tenant_id: TenantId,
    ) -> Result<Box<dyn UserRepositoryTransaction>, UserRepositoryError> {
        let tx = begin_transaction(&self.db).await.map_err(user_error)?;

        Ok(Box::new(SeaOrmUserTransaction { tenant_id, tx }))
    }
}

struct SeaOrmUserTransaction {
    tenant_id: TenantId,
    tx: DatabaseTransaction,
}

#[async_trait]
impl UserRepositoryTransaction for SeaOrmUserTransaction {
    async fn create(&mut self, user: NewUser) -> Result<User, UserRepositoryError> {
        queries::create(&self.tx, self.tenant_id, user).await
    }

    async fn get(&mut self, id: UserId) -> Result<Option<User>, UserRepositoryError> {
        queries::get(&self.tx, self.tenant_id, id).await
    }

    async fn find_by_identity(
        &mut self,
        identity: &OIDCInfo,
    ) -> Result<Option<User>, UserRepositoryError> {
        queries::find_by_identity(&self.tx, self.tenant_id, identity).await
    }

    async fn find_by_email(&mut self, email: &str) -> Result<Option<User>, UserRepositoryError> {
        queries::find_by_email(&self.tx, self.tenant_id, email).await
    }

    async fn create_identity(
        &mut self,
        user_id: UserId,
        identity: OIDCInfo,
    ) -> Result<UserIdentity, UserRepositoryError> {
        queries::create_identity(&self.tx, self.tenant_id, user_id, identity).await
    }

    async fn update(&mut self, id: UserId, patch: UserPatch) -> Result<User, UserRepositoryError> {
        queries::update(&self.tx, self.tenant_id, id, patch).await
    }

    async fn delete(&mut self, id: UserId) -> Result<Option<User>, UserRepositoryError> {
        queries::delete(&self.tx, self.tenant_id, id).await
    }

    async fn commit(self: Box<Self>) -> Result<(), UserRepositoryError> {
        self.tx.commit().await.map_err(user_error)?;

        Ok(())
    }

    async fn rollback(self: Box<Self>) -> Result<(), UserRepositoryError> {
        self.tx.rollback().await.map_err(user_error)?;

        Ok(())
    }
}

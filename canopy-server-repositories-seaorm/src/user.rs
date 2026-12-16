use async_trait::async_trait;
use canopy_server_repositories::{tenant::TenantId, users::*};
use sea_orm::{DatabaseConnection, DatabaseTransaction, TransactionTrait};

use crate::{connection::begin_transaction, error::user_error};

mod queries;

pub struct SeaOrmUserRepository {
    db: DatabaseConnection,
}

impl SeaOrmUserRepository {
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }
}

#[async_trait]
impl UserRepository for SeaOrmUserRepository {
    async fn create(
        &self,
        tenant_id: TenantId,
        profile: Profile,
    ) -> Result<User, UserRepositoryError> {
        queries::create(&self.db, tenant_id, profile).await
    }

    async fn get(
        &self,
        tenant_id: TenantId,
        id: UserId,
    ) -> Result<Option<User>, UserRepositoryError> {
        queries::get(&self.db, tenant_id, id).await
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

    async fn update_profile(
        &self,
        tenant_id: TenantId,
        id: UserId,
        profile: Profile,
    ) -> Result<User, UserRepositoryError> {
        queries::update_profile(&self.db, tenant_id, id, profile).await
    }

    async fn update_status(
        &self,
        tenant_id: TenantId,
        id: UserId,
        status: UserStatus,
    ) -> Result<User, UserRepositoryError> {
        queries::update_status(&self.db, tenant_id, id, status).await
    }

    async fn update_role(
        &self,
        tenant_id: TenantId,
        id: UserId,
        role: UserRole,
    ) -> Result<User, UserRepositoryError> {
        queries::update_role(&self.db, tenant_id, id, role).await
    }

    async fn create_service_account(
        &self,
        tenant_id: TenantId,
        service_account: NewServiceAccount,
    ) -> Result<User, UserRepositoryError> {
        queries::create_service_account(&self.db, tenant_id, service_account).await
    }

    async fn list_service_accounts(
        &self,
        tenant_id: TenantId,
    ) -> Result<Vec<User>, UserRepositoryError> {
        queries::list_service_accounts(&self.db, tenant_id).await
    }

    async fn update_service_account(
        &self,
        tenant_id: TenantId,
        id: UserId,
        patch: ServiceAccountPatch,
    ) -> Result<User, UserRepositoryError> {
        queries::update_service_account(&self.db, tenant_id, id, patch).await
    }

    async fn delete_service_account(
        &self,
        tenant_id: TenantId,
        id: UserId,
    ) -> Result<Option<User>, UserRepositoryError> {
        queries::delete_service_account(&self.db, tenant_id, id).await
    }

    async fn delete(
        &self,
        tenant_id: TenantId,
        id: UserId,
    ) -> Result<Option<User>, UserRepositoryError> {
        queries::delete(&self.db, tenant_id, id).await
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
    async fn create(&mut self, profile: Profile) -> Result<User, UserRepositoryError> {
        queries::create(&self.tx, self.tenant_id, profile).await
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

    async fn update_profile(
        &mut self,
        id: UserId,
        profile: Profile,
    ) -> Result<User, UserRepositoryError> {
        queries::update_profile(&self.tx, self.tenant_id, id, profile).await
    }

    async fn update_status(
        &mut self,
        id: UserId,
        status: UserStatus,
    ) -> Result<User, UserRepositoryError> {
        queries::update_status(&self.tx, self.tenant_id, id, status).await
    }

    async fn update_role(
        &mut self,
        id: UserId,
        role: UserRole,
    ) -> Result<User, UserRepositoryError> {
        queries::update_role(&self.tx, self.tenant_id, id, role).await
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

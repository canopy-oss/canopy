use async_trait::async_trait;
use canopy_server_repositories::webhook::{
    TenantId, UserId, Webhook, WebhookId, WebhookRepository, WebhookRepositoryError,
};
use chrono::{DateTime, Utc};
use sea_orm::{ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter, QueryOrder, Set};
use uuid::Uuid;

use crate::{
    entities::webhook::{ActiveModel, Column, Entity, Model},
    error::webhook_error,
};

impl From<Webhook> for Model {
    fn from(value: Webhook) -> Self {
        Self {
            tenant_id: value.tenant_id.into(),
            id: value.id.into(),
            user_id: value.user_id.into(),
            plugin_instance_id: value.plugin_instance_id.into(),
            function: value.function,
            name: value.name,
            token_prefix: value.token_prefix,
            token_hash: value.token_hash,
            expires_at: value.expires_at,
            last_used_at: value.last_used_at,
            created_at: value.created_at,
            created_by: value.created_by.map(Into::into),
        }
    }
}

impl From<Model> for Webhook {
    fn from(value: Model) -> Self {
        Self {
            id: value.id.into(),
            tenant_id: value.tenant_id.into(),
            user_id: value.user_id.into(),
            plugin_instance_id: value.plugin_instance_id.into(),
            function: value.function,
            name: value.name,
            token_prefix: value.token_prefix,
            token_hash: value.token_hash,
            expires_at: value.expires_at,
            last_used_at: value.last_used_at,
            created_at: value.created_at,
            created_by: value.created_by.map(Into::into),
        }
    }
}

pub struct SeaOrmWebhookRepository {
    db: DatabaseConnection,
}

impl SeaOrmWebhookRepository {
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }
}

#[async_trait]
impl WebhookRepository for SeaOrmWebhookRepository {
    async fn create(&self, webhook: Webhook) -> Result<Webhook, WebhookRepositoryError> {
        let model = Model::from(webhook);

        let row = Entity::insert(ActiveModel::from(model))
            .exec_with_returning(&self.db)
            .await
            .map_err(webhook_error)?;

        Ok(row.into())
    }

    async fn find_by_hash(
        &self,
        token_hash: &[u8],
    ) -> Result<Option<Webhook>, WebhookRepositoryError> {
        let row = Entity::find()
            .filter(Column::TokenHash.eq(token_hash.to_vec()))
            .one(&self.db)
            .await
            .map_err(webhook_error)?;

        Ok(row.map(Into::into))
    }

    async fn list_for_user(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
    ) -> Result<Vec<Webhook>, WebhookRepositoryError> {
        let rows = Entity::find()
            .filter(Column::TenantId.eq(Uuid::from(tenant_id)))
            .filter(Column::UserId.eq(Uuid::from(user_id)))
            .order_by_desc(Column::CreatedAt)
            .all(&self.db)
            .await
            .map_err(webhook_error)?;

        Ok(rows.into_iter().map(Into::into).collect())
    }

    async fn delete(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
        id: WebhookId,
    ) -> Result<bool, WebhookRepositoryError> {
        let result = Entity::delete_many()
            .filter(Column::TenantId.eq(Uuid::from(tenant_id)))
            .filter(Column::UserId.eq(Uuid::from(user_id)))
            .filter(Column::Id.eq(Uuid::from(id)))
            .exec(&self.db)
            .await
            .map_err(webhook_error)?;

        Ok(result.rows_affected > 0)
    }

    async fn touch_last_used(
        &self,
        tenant_id: TenantId,
        id: WebhookId,
        at: DateTime<Utc>,
    ) -> Result<(), WebhookRepositoryError> {
        Entity::update_many()
            .set(ActiveModel {
                last_used_at: Set(Some(at)),
                ..Default::default()
            })
            .filter(Column::TenantId.eq(Uuid::from(tenant_id)))
            .filter(Column::Id.eq(Uuid::from(id)))
            .exec(&self.db)
            .await
            .map_err(webhook_error)?;

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use canopy_server_repositories::{
        plugin::{JsonObject, NewPluginInstance, PluginInstanceId, PluginRepository},
        tenant::{AuthConfig, NewTenant, TenantId, TenantRepository},
        users::{
            HumanDetails, NewUser, ServiceAccountDetails, UserDetails, UserId, UserRepository,
            UserRole,
        },
        webhook::{Webhook, WebhookId, WebhookRepository},
    };
    use chrono::Utc;
    use uuid::Uuid;

    use crate::{
        SeaOrmPluginRepository, SeaOrmTenantRepository, SeaOrmUserRepository,
        SeaOrmWebhookRepository, connect, migrate,
    };

    async fn setup() -> (
        SeaOrmWebhookRepository,
        SeaOrmUserRepository,
        SeaOrmPluginRepository,
        TenantId,
        UserId,
        UserId,
        PluginInstanceId,
    ) {
        let db = connect("sqlite::memory:").await.unwrap();

        migrate(&db).await.unwrap();

        let tenants = SeaOrmTenantRepository::new(db.clone());
        let users = SeaOrmUserRepository::new(db.clone());
        let plugins = SeaOrmPluginRepository::new(db.clone());
        let webhooks = SeaOrmWebhookRepository::new(db);

        let mut tx = tenants
            .begin_create(NewTenant {
                slug: "acme".parse().unwrap(),
                auth: AuthConfig::Disabled,
            })
            .await
            .unwrap();

        tx.set_root_plugin_instance(
            Uuid::nil().into(),
            NewPluginInstance {
                plugin: "@canopy/plugin-workspace".parse().unwrap(),
                parent: None,
                config: JsonObject::new(),
                metadata: JsonObject::new(),
            },
        )
        .await
        .unwrap();

        let tenant = tx.commit().await.unwrap();

        let admin = users
            .create(
                tenant.id,
                NewUser {
                    display_name: "Admin".into(),
                    role: UserRole::Owner,
                    details: UserDetails::Human(HumanDetails {
                        email: "admin@example.com".into(),
                        email_verified: true,
                    }),
                },
            )
            .await
            .unwrap();

        let service_account = users
            .create(
                tenant.id,
                NewUser {
                    display_name: "CI Bot".into(),
                    role: UserRole::Member,
                    details: UserDetails::ServiceAccount(ServiceAccountDetails {
                        description: None,
                        created_by: Some(admin.id),
                    }),
                },
            )
            .await
            .unwrap();

        let instance = plugins
            .create_instance(
                tenant.id,
                admin.id,
                NewPluginInstance {
                    parent: None,
                    plugin: "@canopy/plugin-todo".parse().unwrap(),
                    config: Default::default(),
                    metadata: Default::default(),
                },
            )
            .await
            .unwrap();

        (
            webhooks,
            users,
            plugins,
            tenant.id,
            admin.id,
            service_account.id,
            instance.id,
        )
    }

    fn sample_webhook(
        tenant_id: TenantId,
        user_id: UserId,
        plugin_instance_id: PluginInstanceId,
        created_by: Option<UserId>,
        hash: Vec<u8>,
    ) -> Webhook {
        Webhook {
            id: WebhookId::from(Uuid::now_v7()),
            tenant_id,
            user_id,
            plugin_instance_id,
            function: "create".into(),
            name: "GitHub Hook".into(),
            token_prefix: "cwh_12345678".into(),
            token_hash: hash,
            expires_at: None,
            last_used_at: None,
            created_at: Utc::now(),
            created_by,
        }
    }

    #[tokio::test]
    async fn creates_lists_touches_and_hard_deletes_webhooks() {
        let (webhooks, _, _, tenant_id, admin_id, sa_id, instance_id) = setup().await;

        let created = webhooks
            .create(sample_webhook(
                tenant_id,
                sa_id,
                instance_id,
                Some(admin_id),
                vec![1, 2, 3],
            ))
            .await
            .unwrap();

        let found = webhooks.find_by_hash(&[1, 2, 3]).await.unwrap().unwrap();

        assert_eq!(found.id, created.id);
        assert_eq!(found.function, "create");
        assert!(found.last_used_at.is_none());

        let used_at = Utc::now();

        webhooks
            .touch_last_used(tenant_id, created.id, used_at)
            .await
            .unwrap();

        let listed = webhooks.list_for_user(tenant_id, sa_id).await.unwrap();

        assert_eq!(listed.len(), 1);
        assert!(listed[0].last_used_at.is_some());

        assert!(webhooks.delete(tenant_id, sa_id, created.id).await.unwrap());

        assert!(!webhooks.delete(tenant_id, sa_id, created.id).await.unwrap());

        assert!(webhooks.find_by_hash(&[1, 2, 3]).await.unwrap().is_none());
        assert!(
            webhooks
                .list_for_user(tenant_id, sa_id)
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn cascades_on_plugin_instance_delete_and_clears_created_by_on_creator_delete() {
        let (webhooks, users, plugins, tenant_id, admin_id, sa_id, instance_id) = setup().await;

        let created = webhooks
            .create(sample_webhook(
                tenant_id,
                sa_id,
                instance_id,
                Some(admin_id),
                vec![4, 5, 6],
            ))
            .await
            .unwrap();

        users.delete(tenant_id, admin_id).await.unwrap();

        let after_creator_delete = webhooks.find_by_hash(&[4, 5, 6]).await.unwrap().unwrap();

        assert_eq!(after_creator_delete.id, created.id);
        assert_eq!(after_creator_delete.created_by, None);

        plugins
            .delete_instance(tenant_id, instance_id)
            .await
            .unwrap();

        assert!(webhooks.find_by_hash(&[4, 5, 6]).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn cascades_on_service_account_delete() {
        let (webhooks, users, _, tenant_id, admin_id, sa_id, instance_id) = setup().await;

        webhooks
            .create(sample_webhook(
                tenant_id,
                sa_id,
                instance_id,
                Some(admin_id),
                vec![7, 8, 9],
            ))
            .await
            .unwrap();

        users.delete(tenant_id, sa_id).await.unwrap();

        assert!(webhooks.find_by_hash(&[7, 8, 9]).await.unwrap().is_none());
    }
}

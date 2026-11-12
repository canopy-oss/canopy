use std::{ops::Deref, sync::Arc, time::Duration};

use moka::future::Cache;
use surrealdb::{
    Surreal,
    engine::remote::ws::{Client, Ws, Wss},
    types::{Kind, RecordId, RecordIdKey, SurrealValue, Uuid, Value},
};

use std::borrow::Cow;

use surrealdb::{
    method::{Cancel, Commit, Create, Delete, Insert, Query, Select, Transaction, Update, Upsert},
    opt::{CreateResource, IntoResource},
};

pub mod object_store;
pub mod pending_login;
pub mod plugin_instance;
pub mod tenant;
pub mod user;

// Domain IDs have one fixed table. Their interfaces remain independent of SurrealDB.
macro_rules! impl_record_id {
    ($id:ty, $table:literal) => {
        impl From<$id> for RecordId {
            fn from(value: $id) -> Self {
                Self::new($table, Uuid::from(uuid::Uuid::from(value)))
            }
        }

        impl SurrealValue for $id {
            fn kind_of() -> Kind {
                RecordId::kind_of()
            }

            fn is_value(value: &Value) -> bool {
                matches!(value, Value::RecordId(record)
                    if record.table.as_str() == $table
                        && matches!(&record.key, RecordIdKey::Uuid(_)))
            }

            fn into_value(self) -> Value {
                Value::RecordId(self.into())
            }

            fn from_value(value: Value) -> Result<Self, surrealdb::Error> {
                let record = RecordId::from_value(value)?;
                if record.table.as_str() != $table {
                    return Err(surrealdb::Error::internal(format!(
                        "expected a {} record ID, got {}", $table, record.table
                    )));
                }
                uuid::Uuid::from_value(record.key.into_value()).map(Into::into)
            }
        }
    };
}

impl_record_id!(crate::users::UserId, "user");
impl_record_id!(crate::users::UserIdentityId, "user_identity");
impl_record_id!(crate::tenant::TenantId, "tenant");
impl_record_id!(crate::plugin_instance::PluginInstanceId, "plugin_instance");

impl SurrealValue for crate::tenant::TenantSlug {
    fn kind_of() -> Kind {
        String::kind_of()
    }

    fn is_value(value: &Value) -> bool {
        Self::from_value(value.clone()).is_ok()
    }

    fn into_value(self) -> Value {
        String::from(self).into_value()
    }

    fn from_value(value: Value) -> Result<Self, surrealdb::Error> {
        String::from_value(value)?
            .try_into()
            .map_err(|_| surrealdb::Error::internal("invalid tenant slug".into()))
    }
}

#[derive(Clone)]
pub struct SurrealClientPool {
    client: Arc<Surreal<Client>>,
    tenant_cache: Cache<String, Arc<Surreal<Client>>>,
}

#[derive(Debug, Clone)]
pub struct Config {
    pub max_capacity: u64,
    pub idle_time: Duration,
}

impl SurrealClientPool {
    pub async fn connect(url: &str, config: Config) -> Result<Self, surrealdb::Error> {
        let db: Surreal<Client> = if let Some(endpoint) = url.strip_prefix("wss://") {
            Surreal::new::<Wss>(endpoint).await?
        } else {
            let endpoint = url.strip_prefix("ws://").unwrap_or(url);
            Surreal::new::<Ws>(endpoint).await?
        };

        Ok(Self::new(db, config))
    }

    pub fn new(db: Surreal<Client>, config: Config) -> SurrealClientPool {
        SurrealClientPool {
            client: Arc::new(db),
            tenant_cache: Cache::builder()
                .max_capacity(config.max_capacity)
                .time_to_idle(config.idle_time)
                .build(),
        }
    }

    pub async fn client(
        &self,
        namespace: &str,
        database: &str,
    ) -> Result<ClientQuery, surrealdb::Error> {
        let key = format!("namespace#{namespace}#db#{database}");

        self.tenant_cache
            .try_get_with_by_ref(&key, async {
                let db = self.client.as_ref().clone();
                db.use_ns(namespace).use_db(database).await?;

                Ok::<Arc<Surreal<Client>>, surrealdb::Error>(Arc::new(db))
            })
            .await
            .map(ClientQuery)
            .map_err(|err| (*err).clone())
    }

    pub async fn transaction(
        &self,
        namespace: &str,
        database: &str,
    ) -> Result<TransactionQuery, surrealdb::Error> {
        let client = self.client(namespace, database).await?;
        let transaction = client.0.as_ref().clone().begin().await?;

        Ok(TransactionQuery(transaction))
    }
}

/// Statically dispatched SDK builder interface shared by repository implementations.
#[allow(dead_code)] // Keep the CRUD superset available to shared repository implementations.
pub(crate) trait SurrealQuery: Send + Sync {
    fn query<'a>(&'a self, query: impl Into<Cow<'a, str>>) -> Query<'a, Client>;
    fn create<R>(&self, resource: impl CreateResource<R>) -> Create<'_, Client, R>;
    fn insert<R>(&self, resource: impl IntoResource<R>) -> Insert<'_, Client, R>;
    fn upsert<R>(&self, resource: impl IntoResource<R>) -> Upsert<'_, Client, R>;
    fn select<R>(&self, resource: impl IntoResource<R>) -> Select<'_, Client, R>;
    fn update<R>(&self, resource: impl IntoResource<R>) -> Update<'_, Client, R>;
    fn delete<R>(&self, resource: impl IntoResource<R>) -> Delete<'_, Client, R>;
}

pub struct ClientQuery(Arc<Surreal<Client>>);

impl Deref for ClientQuery {
    type Target = Arc<Surreal<Client>>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

pub struct TransactionQuery(Transaction<Client>);

impl TransactionQuery {
    pub fn commit(self) -> Commit<Client> {
        self.0.commit()
    }

    pub fn cancel(self) -> Cancel<Client> {
        self.0.cancel()
    }
}

impl Deref for TransactionQuery {
    type Target = Transaction<Client>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

macro_rules! impl_query {
    ($wrapper:ty) => {
        impl SurrealQuery for $wrapper {
            fn query<'a>(&'a self, query: impl Into<Cow<'a, str>>) -> Query<'a, Client> {
                self.0.query(query)
            }
            fn create<R>(&self, resource: impl CreateResource<R>) -> Create<'_, Client, R> {
                self.0.create(resource)
            }
            fn insert<R>(&self, resource: impl IntoResource<R>) -> Insert<'_, Client, R> {
                self.0.insert(resource)
            }
            fn upsert<R>(&self, resource: impl IntoResource<R>) -> Upsert<'_, Client, R> {
                self.0.upsert(resource)
            }
            fn select<R>(&self, resource: impl IntoResource<R>) -> Select<'_, Client, R> {
                self.0.select(resource)
            }
            fn update<R>(&self, resource: impl IntoResource<R>) -> Update<'_, Client, R> {
                self.0.update(resource)
            }
            fn delete<R>(&self, resource: impl IntoResource<R>) -> Delete<'_, Client, R> {
                self.0.delete(resource)
            }
        }
    };
}

impl_query!(ClientQuery);
impl_query!(TransactionQuery);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        tenant::TenantId,
        users::{UserId, UserIdentityId},
    };

    fn assert_round_trip<T>(table: &str)
    where
        T: SurrealValue + From<uuid::Uuid> + Into<uuid::Uuid> + Copy,
    {
        let key = uuid::Uuid::new_v4();
        let value = Value::RecordId(RecordId::new(table, Uuid::from(key)));
        assert!(T::is_value(&value));
        let id = T::from_value(value.clone()).unwrap();
        assert_eq!(id.into_value(), value);
        assert_eq!(id.into(), key);
    }

    #[test]
    fn typed_record_ids_round_trip() {
        assert_round_trip::<UserId>("user");
        assert_round_trip::<UserIdentityId>("user_identity");
        assert_round_trip::<TenantId>("tenant");
    }

    #[test]
    fn typed_ids_keep_plain_uuid_text_and_json() {
        let text = "42f28589-2248-475a-9828-84cfa77b40b0";
        let key: uuid::Uuid = text.parse().unwrap();
        let user: UserId = text.parse().unwrap();
        let tenant: TenantId = text.to_uppercase().parse().unwrap();
        let identity: UserIdentityId = key.into();
        assert_eq!(user.to_string(), text);
        assert_eq!(tenant.to_string(), text);
        assert_eq!(identity.to_string(), text);
        let json = serde_json::to_string(&key).unwrap();
        assert_eq!(serde_json::to_string(&user).unwrap(), json);
        assert_eq!(serde_json::to_string(&tenant).unwrap(), json);
        assert_eq!(serde_json::to_string(&identity).unwrap(), json);
        assert_eq!(serde_json::from_str::<UserId>(&json).unwrap(), user);
        assert_eq!(serde_json::from_str::<TenantId>(&json).unwrap(), tenant);
        assert_eq!(
            serde_json::from_str::<UserIdentityId>(&json).unwrap(),
            identity
        );
        assert!("invalid".parse::<UserId>().is_err());
        assert!("invalid".parse::<TenantId>().is_err());
    }

    #[test]
    fn typed_record_ids_reject_wrong_tables_and_non_uuid_keys() {
        let key = uuid::Uuid::new_v4();
        for value in [
            Value::RecordId(RecordId::new("tenant", Uuid::from(key))),
            Value::RecordId(RecordId::new("user_identity", Uuid::from(key))),
            Value::RecordId(RecordId::new("user", key.to_string())),
            Value::RecordId(RecordId::new("user", 123i64)),
            Value::Uuid(Uuid::from(key)),
            Value::None,
        ] {
            assert!(!UserId::is_value(&value));
            assert!(UserId::from_value(value).is_err());
        }
        assert!(TenantId::from_value(UserId::from(key).into_value()).is_err());
        assert!(UserIdentityId::from_value(UserId::from(key).into_value()).is_err());
    }
}

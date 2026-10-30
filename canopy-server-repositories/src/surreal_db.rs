use std::{sync::Arc, time::Duration};

use moka::future::Cache;
use surrealdb::{
    Surreal,
    engine::remote::ws::{Client, Ws, Wss},
    types::{Kind, RecordId, RecordIdKey, SurrealValue, Uuid, Value},
};

pub mod object_store;
pub mod pending_login;
mod query;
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
    ) -> Result<Arc<Surreal<Client>>, surrealdb::Error> {
        let key = format!("namespace#{namespace}#db#{database}");

        self.tenant_cache
            .try_get_with_by_ref(&key, async {
                let db = self.client.as_ref().clone();
                db.use_ns(namespace).use_db(database).await?;

                Ok::<Arc<Surreal<Client>>, surrealdb::Error>(Arc::new(db))
            })
            .await
            .map_err(|err| (*err).clone())
    }
}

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

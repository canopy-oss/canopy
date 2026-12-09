//! Core UUID identifier newtypes shared across Canopy.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

macro_rules! uuid_id {
    ($name:ident) => {
        #[derive(
            Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
        )]
        #[serde(transparent)]
        pub struct $name(Uuid);

        impl From<Uuid> for $name {
            fn from(value: Uuid) -> Self {
                Self(value)
            }
        }

        impl From<$name> for Uuid {
            fn from(value: $name) -> Self {
                value.0
            }
        }

        impl std::str::FromStr for $name {
            type Err = uuid::Error;

            fn from_str(value: &str) -> Result<Self, Self::Err> {
                value.parse::<Uuid>().map(Into::into)
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                std::fmt::Display::fmt(&self.0, f)
            }
        }
    };
}

uuid_id!(TenantId);
uuid_id!(UserId);
uuid_id!(PluginInstanceId);

#[cfg(feature = "surrealdb")]
mod surreal {
    use surrealdb_types::{Error, Kind, RecordId, RecordIdKey, SurrealValue, Uuid, Value};

    use super::{PluginInstanceId, TenantId, UserId};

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

                fn from_value(value: Value) -> Result<Self, Error> {
                    let record = RecordId::from_value(value)?;

                    if record.table.as_str() != $table {
                        return Err(Error::internal(format!(
                            "expected a {} record ID, got {}",
                            $table, record.table
                        )));
                    }

                    uuid::Uuid::from_value(record.key.into_value()).map(Into::into)
                }
            }
        };
    }

    impl_record_id!(UserId, "user");
    impl_record_id!(TenantId, "tenant");
    impl_record_id!(PluginInstanceId, "plugin_instance");
}

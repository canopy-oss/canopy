//! Validated storage key types shared across host, repositories, and plugins.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// Error returned when constructing a storage key from an invalid string.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("storage key must not be empty")]
pub struct StorageKeyError;

impl<E> From<StorageKeyError> for crate::rpc::RpcError<E> {
    fn from(error: StorageKeyError) -> Self {
        Self::Other(anyhow::anyhow!(error))
    }
}

macro_rules! non_empty_key {
    ($name:ident, $doc:literal) => {
        #[doc = $doc]
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(try_from = "String", into = "String")]
        pub struct $name(String);

        impl $name {
            pub fn new(value: impl Into<String>) -> Result<Self, StorageKeyError> {
                Self::try_from(value.into())
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl TryFrom<String> for $name {
            type Error = StorageKeyError;

            fn try_from(value: String) -> Result<Self, Self::Error> {
                if value.is_empty() {
                    return Err(StorageKeyError);
                }

                Ok(Self(value))
            }
        }

        impl TryFrom<&str> for $name {
            type Error = StorageKeyError;

            fn try_from(value: &str) -> Result<Self, Self::Error> {
                Self::try_from(value.to_owned())
            }
        }

        impl std::str::FromStr for $name {
            type Err = StorageKeyError;

            fn from_str(value: &str) -> Result<Self, Self::Err> {
                Self::try_from(value)
            }
        }

        impl AsRef<str> for $name {
            fn as_ref(&self) -> &str {
                &self.0
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(&self.0)
            }
        }

        impl From<$name> for String {
            fn from(value: $name) -> Self {
                value.0
            }
        }
    };
}

non_empty_key!(
    CollectionKey,
    "Non-empty collection identifier for plugin object storage."
);
non_empty_key!(
    RangeKey,
    "Non-empty range key within a plugin object collection."
);

/// Collection key with an optional range key within that collection.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct CompositeKey {
    pub collection_key: CollectionKey,
    pub range_key: Option<RangeKey>,
}

impl CompositeKey {
    pub fn new(collection_key: CollectionKey, range_key: Option<RangeKey>) -> Self {
        Self {
            collection_key,
            range_key,
        }
    }
}

/// Inclusive start and exclusive end bounds for range-key queries.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RangeFilter {
    pub start: Option<RangeKey>,
    pub end: Option<RangeKey>,
}

/// Sort order for object queries.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Direction {
    #[default]
    Asc,
    Desc,
}

/// Query parameters for listing objects in a collection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObjectQuery {
    pub collection_key: CollectionKey,
    pub range: Option<RangeFilter>,
    pub limit: u64,
    pub direction: Direction,
}

/// Stored object with typed payload and metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredObject<T = serde_json::Value> {
    pub key: CompositeKey,
    pub revision: u64,
    pub created_at: DateTime<Utc>,
    pub updated_at: Option<DateTime<Utc>>,
    pub value: T,
}

#[cfg(feature = "surrealdb")]
mod surreal {
    use surrealdb_types::{Error, Kind, SurrealValue, Value};

    use super::{CollectionKey, RangeKey};

    macro_rules! impl_surreal_key {
        ($key:ty, $label:literal) => {
            impl SurrealValue for $key {
                fn kind_of() -> Kind {
                    String::kind_of()
                }

                fn is_value(value: &Value) -> bool {
                    matches!(value, Value::String(text) if !text.is_empty())
                }

                fn into_value(self) -> Value {
                    String::from(self).into_value()
                }

                fn from_value(value: Value) -> Result<Self, Error> {
                    String::from_value(value)?
                        .try_into()
                        .map_err(|_| Error::internal(format!("empty {}", $label)))
                }
            }
        };
    }

    impl_surreal_key!(CollectionKey, "collection key");
    impl_surreal_key!(RangeKey, "range key");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn storage_keys_reject_empty_strings_and_round_trip() {
        assert_eq!(CollectionKey::new(""), Err(StorageKeyError));
        assert_eq!(RangeKey::new(""), Err(StorageKeyError));

        let collection = CollectionKey::new("tasks").unwrap();
        let range = RangeKey::new("2026-12-10T00:00:00Z").unwrap();

        assert_eq!(collection.as_str(), "tasks");
        assert_eq!(range.as_str(), "2026-12-10T00:00:00Z");

        assert_eq!(
            serde_json::from_str::<CollectionKey>("\"tasks\"").unwrap(),
            collection
        );
        assert!(serde_json::from_str::<CollectionKey>("\"\"").is_err());
        assert!(serde_json::from_str::<RangeKey>("\"\"").is_err());
    }
}

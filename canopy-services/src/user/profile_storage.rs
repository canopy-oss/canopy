use std::sync::Arc;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::object_storage::{ObjectKey, ObjectStorage, ObjectStorageError, ObjectStream};

const DEFAULT_USER_PROFILE_PREFIX: ObjectKey = ObjectKey::new_unchecked("user-profiles");

/// Configuration for [`UserProfileStorage`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct UserProfileStorageConfig {
    pub prefix: ObjectKey,
}

impl UserProfileStorageConfig {
    pub fn new(prefix: ObjectKey) -> Self {
        Self { prefix }
    }
}

impl Default for UserProfileStorageConfig {
    fn default() -> Self {
        Self {
            prefix: DEFAULT_USER_PROFILE_PREFIX,
        }
    }
}

/// [`ObjectStorage`] decorator that scopes keys under a configured user-profile prefix.
#[derive(Clone)]
pub struct UserProfileStorage {
    storage: Arc<dyn ObjectStorage>,
    config: UserProfileStorageConfig,
}

impl UserProfileStorage {
    pub fn new(storage: Arc<dyn ObjectStorage>, config: UserProfileStorageConfig) -> Self {
        Self { storage, config }
    }

    fn scoped_key(&self, key: &ObjectKey) -> ObjectKey {
        self.config.prefix.join(key)
    }
}

#[async_trait]
impl ObjectStorage for UserProfileStorage {
    async fn put(&self, key: &ObjectKey, object: ObjectStream) -> Result<(), ObjectStorageError> {
        let scoped = self.scoped_key(key);

        self.storage.put(&scoped, object).await
    }

    async fn get(&self, key: &ObjectKey) -> Result<Option<ObjectStream>, ObjectStorageError> {
        let scoped = self.scoped_key(key);

        self.storage.get(&scoped).await
    }

    async fn delete(&self, key: &ObjectKey) -> Result<(), ObjectStorageError> {
        let scoped = self.scoped_key(key);

        self.storage.delete(&scoped).await
    }
}

#[cfg(test)]
mod tests {
    use canopy_protocol::TenantId;
    use canopy_server_repositories::users::UserId;
    use mockall::predicate::eq;
    use uuid::Uuid;

    use crate::{object_storage::MockObjectStorage, user::UserProfileImageKey};

    use super::*;

    #[test]
    fn default_prefix_is_a_valid_object_key() {
        assert_eq!(
            DEFAULT_USER_PROFILE_PREFIX
                .as_str()
                .parse::<ObjectKey>()
                .unwrap(),
            DEFAULT_USER_PROFILE_PREFIX
        );
    }

    #[tokio::test]
    async fn scopes_all_object_storage_operations_under_prefix() {
        let tenant_id: TenantId = Uuid::from_u128(1).into();
        let user_id: UserId = Uuid::from_u128(2).into();
        let key: ObjectKey = UserProfileImageKey::new(tenant_id, user_id).into();
        let expected_key: ObjectKey = format!("user-profiles/{tenant_id}/{user_id}")
            .parse()
            .unwrap();

        let mut inner = MockObjectStorage::new();
        inner
            .expect_put()
            .withf({
                let expected_key = expected_key.clone();
                move |key, object| {
                    key == &expected_key
                        && object.content_type == "image/png"
                        && object.content_length == Some(3)
                }
            })
            .once()
            .return_once(|_, _| Ok(()));
        inner
            .expect_get()
            .with(eq(expected_key.clone()))
            .once()
            .return_once(|_| Ok(Some(ObjectStream::from_bytes("image/png", &b"png"[..]))));
        inner
            .expect_delete()
            .with(eq(expected_key))
            .once()
            .return_once(|_| Ok(()));

        let profile_storage: Arc<dyn ObjectStorage> = Arc::new(UserProfileStorage::new(
            Arc::new(inner),
            UserProfileStorageConfig::default(),
        ));

        profile_storage
            .put(&key, ObjectStream::from_bytes("image/png", &b"png"[..]))
            .await
            .unwrap();

        let fetched = profile_storage.get(&key).await.unwrap().unwrap();

        assert_eq!(fetched.content_type, "image/png");
        assert_eq!(fetched.collect_bytes().await.unwrap().as_ref(), b"png");

        profile_storage.delete(&key).await.unwrap();
    }
}

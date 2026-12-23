use std::{collections::BTreeSet, sync::Arc};

use async_trait::async_trait;
use canopy_api_client::{CanopyApi, types as api_types};
use canopy_protocol::{PluginInstanceId, UserId};
use uuid::Uuid;

use crate::ClientError;

use super::{
    InstanceUserQuery, MAX_BATCH_SIZE, UserProfileCache, fetch_single_user, format_kinds,
};

/// [`UserProfileCache`] implementation that always calls the underlying [`CanopyApi`].
pub struct PassthroughUserCache {
    api: Arc<dyn CanopyApi>,
}

impl PassthroughUserCache {
    pub fn new(api: Arc<dyn CanopyApi>) -> Self {
        Self { api }
    }
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
impl UserProfileCache for PassthroughUserCache {
    async fn current_user(&self) -> Result<api_types::UserProfile, ClientError> {
        Ok(self.api.me().await?.into_inner())
    }

    async fn get_user(&self, id: UserId) -> Result<Option<api_types::UserProfile>, ClientError> {
        fetch_single_user(self.api.as_ref(), id).await
    }

    async fn get_users(
        &self,
        ids: &BTreeSet<UserId>,
    ) -> Result<Vec<api_types::UserProfile>, ClientError> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }

        if ids.len() == 1 {
            let id = *ids.iter().next().expect("checked non-empty");

            return Ok(self.get_user(id).await?.into_iter().collect());
        }

        let unique: Vec<Uuid> = ids.iter().copied().map(Uuid::from).collect();
        let mut users = Vec::with_capacity(unique.len());

        for chunk in unique.chunks(MAX_BATCH_SIZE) {
            let body = api_types::BatchUsersRequest {
                user_ids: chunk.to_vec(),
            };

            let response = self.api.batch_users(&body).await?.into_inner();

            users.extend(response.users);
        }

        Ok(users)
    }

    async fn list_users(
        &self,
        instance_id: PluginInstanceId,
        request: InstanceUserQuery,
    ) -> Result<api_types::InstanceUserPageResponse, ClientError> {
        let instance_uuid = Uuid::from(instance_id);
        let kinds = format_kinds(request.kinds);

        let response = self
            .api
            .list_instance_users(
                &instance_uuid,
                request.after_display_name,
                request.after_id,
                request.include_inactive,
                kinds,
                request.limit.map(i32::from),
                request.query,
            )
            .await?
            .into_inner();

        Ok(response)
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use canopy_api_client::{MockCanopyApi, ResponseValue};
    use reqwest::{StatusCode, header::HeaderMap};

    use super::*;

    fn make_response_user(id: Uuid, name: &str) -> api_types::UserProfile {
        api_types::UserProfile {
            user_id: id,
            kind: api_types::UserKind::Human,
            role: api_types::UserRole::Member,
            status: api_types::UserStatus::Active,
            display_name: name.to_owned(),
            email: Some(format!("{}@example.com", name.to_lowercase())),
            description: None,
        }
    }

    fn ok_response<T>(inner: T) -> ResponseValue<T> {
        ResponseValue::new(inner, StatusCode::OK, HeaderMap::new())
    }

    #[tokio::test]
    async fn always_delegates_lookups_to_api() {
        let alice_id = Uuid::new_v4();
        let bob_id = Uuid::new_v4();

        let mut api = MockCanopyApi::new();

        api.expect_get_user().times(2).returning(move |_| {
            Ok(ok_response(make_response_user(alice_id, "Alice")))
        });

        api.expect_batch_users().times(2).returning(move |_| {
            Ok(ok_response(api_types::UserListResponse {
                users: vec![
                    make_response_user(alice_id, "Alice"),
                    make_response_user(bob_id, "Bob"),
                ],
            }))
        });

        let cache = PassthroughUserCache::new(Arc::new(api));

        let single_first = cache.get_user(UserId::from(alice_id)).await.unwrap();
        let single_second = cache.get_user(UserId::from(alice_id)).await.unwrap();

        assert_eq!(single_first.unwrap().display_name, "Alice");
        assert_eq!(single_second.unwrap().display_name, "Alice");

        let ids = BTreeSet::from([UserId::from(alice_id), UserId::from(bob_id)]);
        let first = cache.get_users(&ids).await.unwrap();
        let second = cache.get_users(&ids).await.unwrap();

        assert_eq!(first.len(), 2);
        assert_eq!(second.len(), 2);
    }
}

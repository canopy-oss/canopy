//! User profile service and pluggable [`UserProfileCache`] implementations.

use std::{collections::BTreeSet, sync::Arc};

use async_trait::async_trait;
use canopy_api_client::{CanopyApi, types as api_types};
use canopy_protocol::{PluginInstanceId, UserId};
use uuid::Uuid;

use crate::ClientError;

pub mod memory;
pub mod passthrough;

pub use memory::{Clock, InMemoryUserCache, InMemoryUserCacheConfig, SystemClock};
pub use passthrough::PassthroughUserCache;

pub(super) const MAX_BATCH_SIZE: usize = 100;

/// Filter and pagination options for [`UserService::list_users`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InstanceUserQuery {
    pub query: Option<String>,
    pub kinds: Vec<api_types::UserKind>,
    pub include_inactive: Option<bool>,
    pub after_display_name: Option<String>,
    pub after_id: Option<Uuid>,
    pub limit: Option<u16>,
}

/// Outbound port for resolving and searching user profiles, backed by a cache or direct API calls.
#[cfg_attr(any(test, feature = "mock"), mockall::automock)]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
pub trait UserProfileCache: Send + Sync {
    async fn current_user(&self) -> Result<api_types::UserProfile, ClientError>;

    async fn get_user(&self, id: UserId) -> Result<Option<api_types::UserProfile>, ClientError>;

    async fn get_users(
        &self,
        ids: &BTreeSet<UserId>,
    ) -> Result<Vec<api_types::UserProfile>, ClientError>;

    async fn list_users(
        &self,
        instance_id: PluginInstanceId,
        query: InstanceUserQuery,
    ) -> Result<api_types::InstanceUserPageResponse, ClientError>;
}

/// Concrete client service for reading and searching user profiles via a [`UserProfileCache`].
#[derive(Clone)]
pub struct UserService {
    cache: Arc<dyn UserProfileCache>,
}

impl UserService {
    pub fn new(cache: Arc<dyn UserProfileCache>) -> Self {
        Self { cache }
    }

    pub async fn current_user(&self) -> Result<api_types::UserProfile, ClientError> {
        self.cache.current_user().await
    }

    pub async fn get_user(
        &self,
        id: UserId,
    ) -> Result<Option<api_types::UserProfile>, ClientError> {
        self.cache.get_user(id).await
    }

    pub async fn get_users(
        &self,
        ids: &BTreeSet<UserId>,
    ) -> Result<Vec<api_types::UserProfile>, ClientError> {
        self.cache.get_users(ids).await
    }

    pub async fn list_users(
        &self,
        instance_id: PluginInstanceId,
        query: InstanceUserQuery,
    ) -> Result<api_types::InstanceUserPageResponse, ClientError> {
        self.cache.list_users(instance_id, query).await
    }
}

pub(super) async fn fetch_single_user(
    api: &dyn CanopyApi,
    id: UserId,
) -> Result<Option<api_types::UserProfile>, ClientError> {
    let uuid = Uuid::from(id);

    match api.get_user(&uuid).await {
        Ok(response) => Ok(Some(response.into_inner())),
        Err(canopy_api_client::Error::ErrorResponse(response))
            if response.status() == reqwest::StatusCode::NOT_FOUND =>
        {
            Ok(None)
        }
        Err(error) => Err(error.into()),
    }
}

pub(super) fn format_kinds(kinds: Vec<api_types::UserKind>) -> Option<String> {
    if kinds.is_empty() {
        return None;
    }

    let joined = kinds
        .into_iter()
        .map(|kind| match kind {
            api_types::UserKind::Human => "human",
            api_types::UserKind::ServiceAccount => "service_account",
            api_types::UserKind::Agent => "agent",
        })
        .collect::<Vec<_>>()
        .join(",");

    Some(joined)
}

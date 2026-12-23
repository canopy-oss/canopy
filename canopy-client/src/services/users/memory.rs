use std::{
    collections::{BTreeSet, HashMap},
    sync::Arc,
    time::Duration,
};

use async_trait::async_trait;
use canopy_api_client::{CanopyApi, types as api_types};
use canopy_protocol::{PluginInstanceId, UserId};
use futures::{
    FutureExt,
    channel::oneshot,
    future::Shared,
};
use hashlink::LruCache;
use parking_lot::Mutex;
use uuid::Uuid;

use crate::ClientError;

use super::{
    InstanceUserQuery, MAX_BATCH_SIZE, UserProfileCache, fetch_single_user, format_kinds,
};

const DEFAULT_CAPACITY: usize = 1000;
const DEFAULT_TTL: Duration = Duration::from_secs(5 * 60);

type InflightResult = Result<Option<api_types::UserProfile>, String>;
type InflightFuture = Shared<oneshot::Receiver<InflightResult>>;

/// Monotonic millisecond clock abstraction supporting native, WASM, and deterministic tests.
pub trait Clock: Send + Sync {
    fn now_ms(&self) -> u64;
}

/// Platform clock backed by `Instant` on native and `Date.now()` on WASM.
pub struct SystemClock;

impl Clock for SystemClock {
    fn now_ms(&self) -> u64 {
        #[cfg(not(target_arch = "wasm32"))]
        {
            static EPOCH: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
            let epoch = EPOCH.get_or_init(std::time::Instant::now);

            epoch.elapsed().as_millis() as u64
        }

        #[cfg(target_arch = "wasm32")]
        {
            js_sys::Date::now() as u64
        }
    }
}

/// Capacity and TTL settings for [`InMemoryUserCache`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InMemoryUserCacheConfig {
    pub capacity: usize,
    pub ttl: Duration,
}

impl Default for InMemoryUserCacheConfig {
    fn default() -> Self {
        Self {
            capacity: DEFAULT_CAPACITY,
            ttl: DEFAULT_TTL,
        }
    }
}

struct CacheEntry {
    profile: api_types::UserProfile,
    expires_at_ms: u64,
}

struct CacheState {
    profiles: LruCache<UserId, CacheEntry>,
    inflight: HashMap<UserId, InflightFuture>,
}

impl CacheState {
    fn get_cached(&mut self, id: UserId, now_ms: u64) -> Option<api_types::UserProfile> {
        let expired = self
            .profiles
            .peek(&id)
            .is_some_and(|entry| entry.expires_at_ms <= now_ms);

        if expired {
            self.profiles.remove(&id);
            return None;
        }

        self.profiles.get(&id).map(|entry| entry.profile.clone())
    }

    fn put_cached(&mut self, profile: api_types::UserProfile, expires_at_ms: u64) {
        let id = UserId::from(profile.user_id);

        self.profiles.insert(
            id,
            CacheEntry {
                profile,
                expires_at_ms,
            },
        );
    }
}

struct InflightGuard<'a> {
    state: &'a Mutex<CacheState>,
    remaining: Vec<(UserId, oneshot::Sender<InflightResult>)>,
}

impl<'a> InflightGuard<'a> {
    fn new(
        state: &'a Mutex<CacheState>,
        remaining: Vec<(UserId, oneshot::Sender<InflightResult>)>,
    ) -> Self {
        Self { state, remaining }
    }

    fn take_chunk(&mut self, max: usize) -> Vec<(UserId, oneshot::Sender<InflightResult>)> {
        let count = max.min(self.remaining.len());

        self.remaining.drain(..count).collect()
    }

    fn fail_all(mut self, message: &str) {
        if self.remaining.is_empty() {
            return;
        }

        {
            let mut state = self.state.lock();

            for (id, _) in &self.remaining {
                state.inflight.remove(id);
            }
        }

        for (_, sender) in self.remaining.drain(..) {
            let _ = sender.send(Err(message.to_owned()));
        }
    }
}

impl Drop for InflightGuard<'_> {
    fn drop(&mut self) {
        if self.remaining.is_empty() {
            return;
        }

        let mut state = self.state.lock();

        for (id, _) in &self.remaining {
            state.inflight.remove(id);
        }
    }
}

/// [`UserProfileCache`] implementation backed by [`CanopyApi`] with in-memory LRU, TTL, and in-flight coalescing.
pub struct InMemoryUserCache {
    api: Arc<dyn CanopyApi>,
    ttl_ms: u64,
    state: Mutex<CacheState>,
    clock: Arc<dyn Clock>,
}

impl InMemoryUserCache {
    pub fn new(
        api: Arc<dyn CanopyApi>,
        config: InMemoryUserCacheConfig,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            api,
            ttl_ms: u64::try_from(config.ttl.as_millis()).unwrap_or(u64::MAX),
            state: Mutex::new(CacheState {
                profiles: LruCache::new(config.capacity.max(1)),
                inflight: HashMap::new(),
            }),
            clock,
        }
    }

    fn put_cached(&self, profile: api_types::UserProfile, now_ms: u64) {
        let expires_at_ms = now_ms.saturating_add(self.ttl_ms);

        self.state.lock().put_cached(profile, expires_at_ms);
    }

    fn complete_chunk(
        &self,
        chunk: Vec<(UserId, oneshot::Sender<InflightResult>)>,
        fetched: HashMap<UserId, api_types::UserProfile>,
        resolved: &mut HashMap<UserId, api_types::UserProfile>,
    ) {
        let expires_at_ms = self.clock.now_ms().saturating_add(self.ttl_ms);

        {
            let mut state = self.state.lock();

            for (id, _) in &chunk {
                state.inflight.remove(id);
            }

            for profile in fetched.values() {
                state.put_cached(profile.clone(), expires_at_ms);
            }
        }

        for (id, sender) in chunk {
            let profile = fetched.get(&id).cloned();

            let _ = sender.send(Ok(profile.clone()));

            if let Some(profile) = profile {
                resolved.insert(id, profile);
            }
        }
    }

    fn fail_chunk(
        &self,
        chunk: Vec<(UserId, oneshot::Sender<InflightResult>)>,
        message: &str,
    ) {
        {
            let mut state = self.state.lock();

            for (id, _) in &chunk {
                state.inflight.remove(id);
            }
        }

        for (_, sender) in chunk {
            let _ = sender.send(Err(message.to_owned()));
        }
    }
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
impl UserProfileCache for InMemoryUserCache {
    async fn current_user(&self) -> Result<api_types::UserProfile, ClientError> {
        let profile = self.api.me().await?.into_inner();
        let now_ms = self.clock.now_ms();

        self.put_cached(profile.clone(), now_ms);

        Ok(profile)
    }

    async fn get_user(&self, id: UserId) -> Result<Option<api_types::UserProfile>, ClientError> {
        let mut users = self.get_users(&BTreeSet::from([id])).await?;

        Ok(users.pop())
    }

    async fn get_users(
        &self,
        ids: &BTreeSet<UserId>,
    ) -> Result<Vec<api_types::UserProfile>, ClientError> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }

        let now_ms = self.clock.now_ms();
        let mut resolved: HashMap<UserId, api_types::UserProfile> = HashMap::new();
        let mut waiters: Vec<(UserId, InflightFuture)> = Vec::new();
        let mut leaders: Vec<(UserId, oneshot::Sender<InflightResult>)> = Vec::new();

        {
            let mut state = self.state.lock();

            for &id in ids {
                if let Some(profile) = state.get_cached(id, now_ms) {
                    resolved.insert(id, profile);
                } else if let Some(existing) = state.inflight.get(&id) {
                    waiters.push((id, existing.clone()));
                } else {
                    let (sender, receiver) = oneshot::channel();
                    let shared = receiver.shared();

                    state.inflight.insert(id, shared);
                    leaders.push((id, sender));
                }
            }
        }

        let mut guard = InflightGuard::new(&self.state, leaders);

        while !guard.remaining.is_empty() {
            let chunk = guard.take_chunk(MAX_BATCH_SIZE);

            let fetched = if chunk.len() == 1 {
                let id = chunk[0].0;

                match fetch_single_user(self.api.as_ref(), id).await {
                    Ok(Some(profile)) => HashMap::from([(id, profile)]),
                    Ok(None) => HashMap::new(),
                    Err(error) => {
                        let message = error.to_string();

                        self.fail_chunk(chunk, &message);
                        guard.fail_all(&message);

                        return Err(error);
                    }
                }
            } else {
                let body = api_types::BatchUsersRequest {
                    user_ids: chunk.iter().map(|(id, _)| Uuid::from(*id)).collect(),
                };

                match self.api.batch_users(&body).await {
                    Ok(response) => response
                        .into_inner()
                        .users
                        .into_iter()
                        .map(|user| (UserId::from(user.user_id), user))
                        .collect(),
                    Err(error) => {
                        let error = ClientError::from(error);
                        let message = error.to_string();

                        self.fail_chunk(chunk, &message);
                        guard.fail_all(&message);

                        return Err(error);
                    }
                }
            };

            self.complete_chunk(chunk, fetched, &mut resolved);
        }

        for (id, future) in waiters {
            match future.await {
                Ok(Ok(Some(profile))) => {
                    resolved.insert(id, profile);
                }
                Ok(Ok(None)) => {}
                Ok(Err(message)) => {
                    return Err(ClientError::Api(anyhow::anyhow!("{message}")));
                }
                Err(_) => {
                    return Err(ClientError::Api(anyhow::anyhow!(
                        "in-flight user lookup was cancelled"
                    )));
                }
            }
        }

        let ordered = ids
            .iter()
            .filter_map(|id| resolved.remove(id))
            .collect();

        Ok(ordered)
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

        let now_ms = self.clock.now_ms();

        for user in &response.users {
            self.put_cached(user.clone(), now_ms);
        }

        Ok(response)
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use canopy_api_client::{MockCanopyApi, ResponseValue};
    use reqwest::{StatusCode, header::HeaderMap};
    use tokio::sync::Notify;

    use super::*;

    struct TestClock(AtomicU64);

    impl TestClock {
        fn new(initial: u64) -> Arc<Self> {
            Arc::new(Self(AtomicU64::new(initial)))
        }

        fn advance(&self, delta_ms: u64) {
            self.0.fetch_add(delta_ms, Ordering::SeqCst);
        }
    }

    impl Clock for TestClock {
        fn now_ms(&self) -> u64 {
            self.0.load(Ordering::SeqCst)
        }
    }

    fn sample_user(id: Uuid, name: &str) -> api_types::UserProfile {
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
    async fn caches_hits_and_expires_after_ttl() {
        let clock = TestClock::new(1_000);
        let alice_id = Uuid::new_v4();

        let mut api = MockCanopyApi::new();

        api.expect_get_user()
            .times(2)
            .returning(move |_| Ok(ok_response(sample_user(alice_id, "Alice"))));

        let cache = InMemoryUserCache::new(
            Arc::new(api),
            InMemoryUserCacheConfig {
                capacity: 10,
                ttl: Duration::from_secs(5),
            },
            clock.clone(),
        );

        let alice = UserId::from(alice_id);

        let first = cache.get_user(alice).await.unwrap().unwrap();

        assert_eq!(first.display_name, "Alice");

        // Second lookup hits the cache.
        let second = cache.get_users(&BTreeSet::from([alice])).await.unwrap();

        assert_eq!(second.len(), 1);

        // Advancing past TTL triggers a fresh API call.
        clock.advance(5_000);

        let third = cache.get_user(alice).await.unwrap().unwrap();

        assert_eq!(third.display_name, "Alice");
    }

    #[tokio::test]
    async fn evicts_least_recently_used_entry_at_capacity() {
        let clock = TestClock::new(1_000);
        let u1 = Uuid::new_v4();
        let u2 = Uuid::new_v4();
        let u3 = Uuid::new_v4();

        let mut api = MockCanopyApi::new();

        api.expect_batch_users().times(1).returning(|body| {
            Ok(ok_response(api_types::UserListResponse {
                users: body
                    .user_ids
                    .iter()
                    .map(|&id| sample_user(id, "User"))
                    .collect(),
            }))
        });

        api.expect_get_user()
            .times(2)
            .returning(|&id| Ok(ok_response(sample_user(id, "User"))));

        let cache = InMemoryUserCache::new(
            Arc::new(api),
            InMemoryUserCacheConfig {
                capacity: 2,
                ttl: Duration::from_secs(60),
            },
            clock,
        );

        cache
            .get_users(&BTreeSet::from([UserId::from(u1), UserId::from(u2)]))
            .await
            .unwrap();

        // Touch u1 so u2 becomes LRU.
        cache.get_user(UserId::from(u1)).await.unwrap();

        // Insert u3 -> evicts u2.
        cache.get_user(UserId::from(u3)).await.unwrap();

        // u1 and u3 hit cache; u2 requires a fresh fetch.
        cache
            .get_users(&BTreeSet::from([UserId::from(u1), UserId::from(u3)]))
            .await
            .unwrap();

        cache.get_user(UserId::from(u2)).await.unwrap();
    }

    #[tokio::test]
    async fn list_users_and_current_user_warm_cache() {
        let clock = TestClock::new(1_000);
        let bob_id = Uuid::new_v4();
        let me_id = Uuid::new_v4();
        let instance = PluginInstanceId::from(Uuid::new_v4());

        let mut api = MockCanopyApi::new();

        api.expect_get_user().never();
        api.expect_batch_users().never();

        api.expect_me().times(1).returning(move || {
            Ok(ok_response(api_types::UserProfile {
                user_id: me_id,
                kind: api_types::UserKind::Human,
                role: api_types::UserRole::Owner,
                status: api_types::UserStatus::Active,
                display_name: "Me".to_owned(),
                email: Some("me@example.com".to_owned()),
                description: None,
            }))
        });

        api.expect_list_instance_users()
            .times(1)
            .returning(move |_, _, _, _, _, _, _| {
                Ok(ok_response(api_types::InstanceUserPageResponse {
                    users: vec![sample_user(bob_id, "Bob")],
                    next: None,
                }))
            });

        let cache = InMemoryUserCache::new(
            Arc::new(api),
            InMemoryUserCacheConfig {
                capacity: 10,
                ttl: Duration::from_secs(60),
            },
            clock,
        );

        let me = cache.current_user().await.unwrap();
        assert_eq!(me.display_name, "Me");

        let page = cache
            .list_users(instance, InstanceUserQuery::default())
            .await
            .unwrap();

        assert_eq!(page.users.len(), 1);

        let cached = cache
            .get_users(&BTreeSet::from([UserId::from(me_id), UserId::from(bob_id)]))
            .await
            .unwrap();

        assert_eq!(cached.len(), 2);

        let names: BTreeSet<&str> = cached.iter().map(|u| u.display_name.as_str()).collect();
        assert_eq!(names, BTreeSet::from(["Me", "Bob"]));
    }

    #[tokio::test]
    async fn coalesces_concurrent_inflight_requests() {
        let clock = TestClock::new(1_000);
        let alice_id = Uuid::new_v4();
        let bob_id = Uuid::new_v4();
        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());

        let mut api = MockCanopyApi::new();

        let started_batch = Arc::clone(&started);
        let release_batch = Arc::clone(&release);

        // First caller fetches [alice, bob] in a batch and pauses mid-flight.
        api.expect_batch_users().times(1).returning(move |body| {
            assert_eq!(body.user_ids.len(), 2);
            started_batch.notify_one();

            let release = Arc::clone(&release_batch);
            let users = body
                .user_ids
                .iter()
                .map(|&id| {
                    let name = if id == alice_id { "Alice" } else { "Bob" };
                    sample_user(id, name)
                })
                .collect();

            // Block the mock future until the second caller has subscribed to inflight.
            futures::executor::block_on(release.notified());

            Ok(ok_response(api_types::UserListResponse { users }))
        });

        // Second caller requests alice while batch is inflight -> zero extra API calls.
        api.expect_get_user().never();

        let cache = Arc::new(InMemoryUserCache::new(
            Arc::new(api),
            InMemoryUserCacheConfig {
                capacity: 10,
                ttl: Duration::from_secs(60),
            },
            clock,
        ));

        let cache_a = Arc::clone(&cache);
        let task_a = tokio::task::spawn_blocking(move || {
            tokio::runtime::Handle::current().block_on(cache_a.get_users(&BTreeSet::from([
                UserId::from(alice_id),
                UserId::from(bob_id),
            ])))
        });

        started.notified().await;

        let cache_b = Arc::clone(&cache);
        let task_b = tokio::spawn(async move { cache_b.get_user(UserId::from(alice_id)).await });

        tokio::task::yield_now().await;
        release.notify_one();

        let first = task_a.await.unwrap().unwrap();
        let second = task_b.await.unwrap().unwrap().unwrap();

        assert_eq!(first.len(), 2);
        assert_eq!(second.display_name, "Alice");
    }

    #[tokio::test]
    async fn partial_overlap_coalesces_shared_ids_and_fetches_disjoint_ids() {
        let clock = TestClock::new(1_000);
        let alice_id = Uuid::new_v4();
        let bob_id = Uuid::new_v4();
        let carol_id = Uuid::new_v4();
        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());

        let mut api = MockCanopyApi::new();

        let started_batch = Arc::clone(&started);
        let release_batch = Arc::clone(&release);

        api.expect_batch_users().times(1).returning(move |body| {
            let requested: BTreeSet<Uuid> = body.user_ids.iter().copied().collect();

            assert_eq!(requested, BTreeSet::from([alice_id, bob_id]));
            started_batch.notify_one();

            futures::executor::block_on(release_batch.notified());

            Ok(ok_response(api_types::UserListResponse {
                users: vec![
                    sample_user(alice_id, "Alice"),
                    sample_user(bob_id, "Bob"),
                ],
            }))
        });

        // Caller 2 requests {bob, carol}; bob is inflight so only carol hits GET /api/users/{id}.
        api.expect_get_user().times(1).returning(move |&id| {
            assert_eq!(id, carol_id);

            Ok(ok_response(sample_user(carol_id, "Carol")))
        });

        let cache = Arc::new(InMemoryUserCache::new(
            Arc::new(api),
            InMemoryUserCacheConfig {
                capacity: 10,
                ttl: Duration::from_secs(60),
            },
            clock,
        ));

        let cache_a = Arc::clone(&cache);
        let task_a = tokio::task::spawn_blocking(move || {
            tokio::runtime::Handle::current().block_on(cache_a.get_users(&BTreeSet::from([
                UserId::from(alice_id),
                UserId::from(bob_id),
            ])))
        });

        started.notified().await;

        let cache_b = Arc::clone(&cache);
        let task_b = tokio::spawn(async move {
            cache_b
                .get_users(&BTreeSet::from([
                    UserId::from(bob_id),
                    UserId::from(carol_id),
                ]))
                .await
        });

        tokio::task::yield_now().await;
        release.notify_one();

        let first = task_a.await.unwrap().unwrap();
        let second = task_b.await.unwrap().unwrap();

        let first_names: BTreeSet<&str> = first.iter().map(|u| u.display_name.as_str()).collect();
        let second_names: BTreeSet<&str> = second.iter().map(|u| u.display_name.as_str()).collect();

        assert_eq!(first_names, BTreeSet::from(["Alice", "Bob"]));
        assert_eq!(second_names, BTreeSet::from(["Bob", "Carol"]));
    }

    #[tokio::test]
    async fn leader_error_propagates_to_waiters_and_clears_inflight_for_retry() {
        let clock = TestClock::new(1_000);
        let alice_id = Uuid::new_v4();
        let bob_id = Uuid::new_v4();
        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());

        let mut api = MockCanopyApi::new();

        let started_batch = Arc::clone(&started);
        let release_batch = Arc::clone(&release);

        api.expect_batch_users().times(1).returning(move |_| {
            started_batch.notify_one();
            futures::executor::block_on(release_batch.notified());

            Err(canopy_api_client::Error::ErrorResponse(ResponseValue::new(
                api_types::ErrorResponse {
                    code: 500,
                    message: "upstream failure".to_owned(),
                },
                StatusCode::INTERNAL_SERVER_ERROR,
                HeaderMap::new(),
            )))
        });

        // After the failed inflight request clears, a subsequent retry succeeds.
        api.expect_get_user()
            .times(1)
            .returning(move |_| Ok(ok_response(sample_user(alice_id, "Alice"))));

        let cache = Arc::new(InMemoryUserCache::new(
            Arc::new(api),
            InMemoryUserCacheConfig {
                capacity: 10,
                ttl: Duration::from_secs(60),
            },
            clock,
        ));

        let cache_a = Arc::clone(&cache);
        let task_a = tokio::task::spawn_blocking(move || {
            tokio::runtime::Handle::current().block_on(cache_a.get_users(&BTreeSet::from([
                UserId::from(alice_id),
                UserId::from(bob_id),
            ])))
        });

        started.notified().await;

        let cache_b = Arc::clone(&cache);
        let task_b = tokio::spawn(async move { cache_b.get_user(UserId::from(alice_id)).await });

        tokio::task::yield_now().await;
        release.notify_one();

        assert!(task_a.await.unwrap().is_err());
        assert!(task_b.await.unwrap().is_err());
        assert!(cache.state.lock().inflight.is_empty());

        let retried = cache.get_user(UserId::from(alice_id)).await.unwrap().unwrap();

        assert_eq!(retried.display_name, "Alice");
    }

    #[tokio::test]
    async fn dropping_inflight_guard_clears_inflight_and_wakes_waiters() {
        let clock = TestClock::new(1_000);
        let alice_id = Uuid::new_v4();
        let alice = UserId::from(alice_id);

        let mut api = MockCanopyApi::new();

        api.expect_get_user()
            .times(1)
            .returning(move |_| Ok(ok_response(sample_user(alice_id, "Alice"))));

        let cache = Arc::new(InMemoryUserCache::new(
            Arc::new(api),
            InMemoryUserCacheConfig {
                capacity: 10,
                ttl: Duration::from_secs(60),
            },
            clock,
        ));

        let (sender, receiver) = oneshot::channel();

        cache.state.lock().inflight.insert(alice, receiver.shared());

        let guard = InflightGuard::new(&cache.state, vec![(alice, sender)]);

        let cache_waiter = Arc::clone(&cache);
        let waiter = tokio::spawn(async move { cache_waiter.get_user(alice).await });

        tokio::task::yield_now().await;

        // Simulate the leader future being cancelled mid-request.
        drop(guard);

        let waiter_result = waiter.await.unwrap();

        assert!(waiter_result.is_err());
        assert!(cache.state.lock().inflight.is_empty());

        let recovered = cache.get_user(alice).await.unwrap().unwrap();

        assert_eq!(recovered.display_name, "Alice");
    }

    #[tokio::test]
    async fn missing_users_resolve_to_none_and_are_not_cached() {
        let clock = TestClock::new(1_000);
        let missing_id = Uuid::new_v4();
        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());

        let mut api = MockCanopyApi::new();

        let started_get = Arc::clone(&started);
        let release_get = Arc::clone(&release);
        let calls = Arc::new(AtomicU64::new(0));
        let calls_ref = Arc::clone(&calls);

        api.expect_get_user().times(2).returning(move |_| {
            let attempt = calls_ref.fetch_add(1, Ordering::SeqCst);

            if attempt == 0 {
                started_get.notify_one();
                futures::executor::block_on(release_get.notified());
            }

            Err(canopy_api_client::Error::ErrorResponse(ResponseValue::new(
                api_types::ErrorResponse {
                    code: 404,
                    message: "User not found".to_owned(),
                },
                StatusCode::NOT_FOUND,
                HeaderMap::new(),
            )))
        });

        let cache = Arc::new(InMemoryUserCache::new(
            Arc::new(api),
            InMemoryUserCacheConfig {
                capacity: 10,
                ttl: Duration::from_secs(60),
            },
            clock,
        ));

        let missing = UserId::from(missing_id);

        let cache_a = Arc::clone(&cache);
        let task_a = tokio::task::spawn_blocking(move || {
            tokio::runtime::Handle::current().block_on(cache_a.get_user(missing))
        });

        started.notified().await;

        let cache_b = Arc::clone(&cache);
        let task_b = tokio::spawn(async move { cache_b.get_user(missing).await });

        tokio::task::yield_now().await;
        release.notify_one();

        assert!(task_a.await.unwrap().unwrap().is_none());
        assert!(task_b.await.unwrap().unwrap().is_none());

        // Second lookup hits the API again because misses are not cached.
        assert!(cache.get_user(missing).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn large_batch_chunks_at_max_batch_size_and_isolates_chunk_failures() {
        let clock = TestClock::new(1_000);
        let ids: Vec<UserId> = (0..MAX_BATCH_SIZE + 5)
            .map(|_| UserId::from(Uuid::new_v4()))
            .collect();

        let id_set: BTreeSet<UserId> = ids.iter().copied().collect();
        let ordered_ids: Vec<UserId> = id_set.iter().copied().collect();

        let mut api = MockCanopyApi::new();
        let batch_calls = Arc::new(AtomicU64::new(0));
        let batch_calls_ref = Arc::clone(&batch_calls);

        api.expect_batch_users().times(3).returning(move |body| {
            let call = batch_calls_ref.fetch_add(1, Ordering::SeqCst);

            match call {
                0 => {
                    assert_eq!(body.user_ids.len(), MAX_BATCH_SIZE);

                    Ok(ok_response(api_types::UserListResponse {
                        users: body
                            .user_ids
                            .iter()
                            .map(|&id| sample_user(id, "Chunk1"))
                            .collect(),
                    }))
                }
                1 => {
                    assert_eq!(body.user_ids.len(), 5);

                    Err(canopy_api_client::Error::ErrorResponse(ResponseValue::new(
                        api_types::ErrorResponse {
                            code: 500,
                            message: "chunk 2 failed".to_owned(),
                        },
                        StatusCode::INTERNAL_SERVER_ERROR,
                        HeaderMap::new(),
                    )))
                }
                2 => {
                    assert_eq!(body.user_ids.len(), 5);

                    Ok(ok_response(api_types::UserListResponse {
                        users: body
                            .user_ids
                            .iter()
                            .map(|&id| sample_user(id, "Chunk2"))
                            .collect(),
                    }))
                }
                _ => unreachable!(),
            }
        });

        let cache = InMemoryUserCache::new(
            Arc::new(api),
            InMemoryUserCacheConfig {
                capacity: 200,
                ttl: Duration::from_secs(60),
            },
            clock,
        );

        // Chunk 1 succeeds and caches 100 users; chunk 2 fails.
        assert!(cache.get_users(&id_set).await.is_err());
        assert!(cache.state.lock().inflight.is_empty());

        // Retrying the full set only fetches the 5 uncached IDs from chunk 2.
        let resolved = cache.get_users(&id_set).await.unwrap();

        assert_eq!(resolved.len(), ordered_ids.len());
    }

    #[tokio::test]
    async fn empty_get_users_makes_no_api_calls() {
        let clock = TestClock::new(1_000);
        let mut api = MockCanopyApi::new();

        api.expect_get_user().never();
        api.expect_batch_users().never();

        let cache = InMemoryUserCache::new(
            Arc::new(api),
            InMemoryUserCacheConfig::default(),
            clock,
        );

        let users = cache.get_users(&BTreeSet::new()).await.unwrap();

        assert!(users.is_empty());
    }
}

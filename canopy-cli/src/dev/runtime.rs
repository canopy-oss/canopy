use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    io::Cursor,
    sync::{Arc, Mutex, RwLock},
};

use async_trait::async_trait;
use canopy_host_nsh::{ThemeAppearanceMode, ThemeId, ThemeRadius, ThemeSettings};
use canopy_live_crdt::LiveOp;
use canopy_plugin::{
    live::{LiveDiffEventPayload, LivePresenceEventPayload, LiveStateEventPayload},
    user::{UserKindWire, UserProfileWire, UserRoleWire, UserStatusWire},
};
use canopy_protocol::{
    AcpSessionId, JsonObject, LiveObjectId, LiveObjectName, PluginDigest, PluginFilePath,
    PluginInstanceId, PluginName, PluginPolicy, PluginVersion, TenantId, UserId,
};
use canopy_server_repositories::{
    live_object::{LiveObjectPage, LiveObjectQuery, LiveObjectRecord},
    plugin::{
        ChildCursor, ChildPage, ChildQuery, CollectionKey, CompositeKey, Direction,
        NewPluginInstance, Object, ObjectCursor, ObjectPage, PluginInstance, Put, Query, RangeKey,
    },
};
use canopy_services::{
    acp::NewAgentSession,
    plugins::{PluginDataCache, PluginDataCacheError, archive::sha256_digest},
    rpc::{
        CanopyPluginRuntime, InstalledPluginSummary, InstanceUserCursor, InstanceUserProfilePage,
        InstanceUserQuery, LiveObjectMutateResult, LiveObjectReadResult, NewLiveObjectInput,
        NewNamedLiveObjectInput, PluginRuntimeError, UserKind, UserProfile, UserRole, UserStatus,
    },
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::{io::AsyncRead, sync::broadcast};
use uuid::Uuid;

use super::live::SandboxLiveStore;

const MAX_LOG_ENTRIES: usize = 200;

/// In-memory [`PluginDataCache`] backing `QuickJsPluginExecutor` during `canopy plugin dev`.
#[derive(Default)]
pub struct SandboxPluginCache {
    files: RwLock<HashMap<(PluginDigest, PluginFilePath), Vec<u8>>>,
    digests: RwLock<HashMap<PluginName, PluginDigest>>,
}

impl SandboxPluginCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn put_file(&self, name: PluginName, path: PluginFilePath, bytes: Vec<u8>) -> PluginDigest {
        let digest = sha256_digest(
            format!("{name}:")
                .as_bytes()
                .iter()
                .chain(bytes.iter())
                .copied()
                .collect::<Vec<_>>()
                .as_slice(),
        );

        let previous = self
            .digests
            .write()
            .expect("sandbox digest lock")
            .insert(name, digest.clone());

        let mut files = self.files.write().expect("sandbox cache lock");

        if let Some(old_digest) = previous
            && old_digest != digest
        {
            files.retain(|(stored_digest, _), _| stored_digest != &old_digest);
        }

        files.insert((digest.clone(), path), bytes);

        digest
    }

    pub fn digest_for(&self, name: &PluginName) -> PluginDigest {
        if let Some(digest) = self
            .digests
            .read()
            .expect("sandbox digest lock")
            .get(name)
            .cloned()
        {
            return digest;
        }

        sha256_digest(name.as_str().as_bytes())
    }
}

#[async_trait]
impl PluginDataCache for SandboxPluginCache {
    async fn open(
        &self,
        digest: &PluginDigest,
        path: &PluginFilePath,
    ) -> Result<Option<Box<dyn AsyncRead + Send + Unpin>>, PluginDataCacheError> {
        let bytes = self
            .files
            .read()
            .expect("sandbox cache lock")
            .get(&(digest.clone(), path.clone()))
            .cloned();

        Ok(bytes.map(|data| Box::new(Cursor::new(data)) as Box<dyn AsyncRead + Send + Unpin>))
    }
}

/// Active simulated shell scenario controlled by the browser workbench or `/__dev/scenario`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SandboxScenario {
    pub user: String,
    pub theme: ThemeId,
    pub appearance: ThemeAppearanceMode,
    pub density: canopy_host_nsh::ThemeDensity,
    pub radius: ThemeRadius,
    pub font_size: u16,
    pub link_state: String,
}

impl Default for SandboxScenario {
    fn default() -> Self {
        Self {
            user: "alice".to_owned(),
            theme: ThemeId::Neutral,
            appearance: ThemeAppearanceMode::Dark,
            density: canopy_host_nsh::ThemeDensity::Default,
            radius: ThemeRadius::Default,
            font_size: canopy_host_nsh::DEFAULT_FONT_SIZE,
            link_state: "connected".to_owned(),
        }
    }
}

impl SandboxScenario {
    pub fn theme_settings(&self) -> ThemeSettings {
        ThemeSettings {
            theme: self.theme,
            appearance: self.appearance,
            density: self.density,
            radius: self.radius,
            font_size: self.font_size,
        }
    }
}

/// Seeded persona available in the sandbox roster.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SandboxPersona {
    pub handle: String,
    pub profile: UserProfile,
}

impl SandboxPersona {
    pub fn to_wire(&self) -> UserProfileWire {
        user_profile_to_wire(&self.profile)
    }
}

/// Optional JSON fixture passed via `--seed` to pre-populate sandbox state on startup and reset.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SandboxSeed {
    #[serde(default)]
    pub config: Option<JsonObject>,
    #[serde(default)]
    pub scenario: Option<SandboxScenario>,
    #[serde(default)]
    pub objects: Vec<SeedObject>,
    #[serde(default)]
    pub children: Vec<SeedChild>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SeedObject {
    pub collection_key: String,
    #[serde(default)]
    pub range_key: Option<String>,
    pub value: Value,
    #[serde(default)]
    pub created_by: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SeedChild {
    #[serde(default)]
    pub id: Option<Uuid>,
    pub name: String,
    #[serde(default)]
    pub config: JsonObject,
    #[serde(default)]
    pub metadata: JsonObject,
    #[serde(default)]
    pub objects: Vec<SeedObject>,
}

/// Mounted nested surface tracked by `canopy.mountSurface`.
#[derive(Debug, Clone)]
pub struct MountedSurface {
    pub instance_id: PluginInstanceId,
    pub name: PluginName,
}

/// Recorded RPC invocation for the workbench inspector and `/__dev/logs`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RpcLogEntry {
    pub timestamp: DateTime<Utc>,
    pub user: String,
    pub instance_id: String,
    pub function: String,
    pub args: Value,
    pub ok: bool,
    pub duration_ms: u64,
    pub error: Option<String>,
}

/// Recorded plugin event emitted by `service.ts`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EventLogEntry {
    pub timestamp: DateTime<Utc>,
    pub instance_id: String,
    pub name: String,
    pub payload: Value,
}

/// Captured ACP agent session request triggered by a plugin.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CapturedAgentSession {
    pub session_id: String,
    pub timestamp: DateTime<Utc>,
    pub instance_id: String,
    pub agent_id: String,
    pub agent_handle: String,
    pub prompt: String,
    pub context: Option<Value>,
    pub subscriptions: Vec<String>,
}

/// Recorded browser or server runtime error.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeErrorEntry {
    pub timestamp: DateTime<Utc>,
    pub source: String,
    pub message: String,
}

/// Broadcast message pushed over `/__dev/ws` to connected workbench browsers.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum DevWsMessage {
    Reload {
        generation: u64,
        target: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        plugin_name: Option<String>,
    },
    BuildError {
        error: Option<String>,
    },
    Theme {
        theme: Value,
    },
    LinkState {
        state: String,
    },
    Scenario {
        scenario: SandboxScenario,
        current_user: UserProfileWire,
    },
    PluginEvent {
        instance_id: String,
        name: String,
        payload: Value,
    },
    AgentSession {
        session: CapturedAgentSession,
    },
    LiveDiff {
        client_id: String,
        payload: LiveDiffEventPayload,
    },
    LivePresence {
        client_id: String,
        payload: LivePresenceEventPayload,
    },
    LiveState {
        client_id: String,
        payload: LiveStateEventPayload,
    },
}

type InstanceObjectMap = HashMap<PluginInstanceId, BTreeMap<(String, Option<String>), Object>>;

/// Shared mutable state for a running `canopy plugin dev` session.
pub struct SandboxState {
    pub tenant_id: TenantId,
    pub root_instance_id: PluginInstanceId,
    pub personas: Vec<SandboxPersona>,
    pub scenario: RwLock<SandboxScenario>,
    pub instances: RwLock<HashMap<PluginInstanceId, PluginInstance>>,
    pub objects: RwLock<InstanceObjectMap>,
    pub live: Mutex<SandboxLiveStore>,
    pub frontends: RwLock<HashMap<PluginName, String>>,
    pub assets: RwLock<HashMap<PluginName, HashMap<String, Vec<u8>>>>,
    pub installed: RwLock<HashMap<PluginName, InstalledPluginSummary>>,
    pub surfaces: RwLock<HashMap<String, MountedSurface>>,
    pub build_error: RwLock<Option<String>>,
    pub generation: RwLock<u64>,
    pub last_built_at: RwLock<DateTime<Utc>>,
    pub rpc_logs: RwLock<VecDeque<RpcLogEntry>>,
    pub event_logs: RwLock<VecDeque<EventLogEntry>>,
    pub error_logs: RwLock<VecDeque<RuntimeErrorEntry>>,
    pub agent_sessions: RwLock<VecDeque<CapturedAgentSession>>,
    pub agent_auto_reply: RwLock<bool>,
    pub ws_tx: broadcast::Sender<DevWsMessage>,
    initial_config: JsonObject,
    seed: Option<SandboxSeed>,
}

impl SandboxState {
    pub fn new(
        plugin: PluginName,
        initial_config: JsonObject,
        frontend_code: String,
        assets: HashMap<String, Vec<u8>>,
        seed: Option<SandboxSeed>,
    ) -> Arc<Self> {
        let tenant_id = TenantId::from(Uuid::new_v4());
        let root_instance_id = PluginInstanceId::from(Uuid::new_v4());
        let personas = default_personas();
        let owner_id = personas[0].profile.user_id;
        let now = Utc::now();

        let mut merged_config = initial_config.clone();

        if let Some(seed_cfg) = seed.as_ref().and_then(|s| s.config.clone()) {
            merge_json_object(&mut merged_config, seed_cfg);
        }

        let initial_scenario = seed
            .as_ref()
            .and_then(|s| s.scenario.clone())
            .unwrap_or_default();

        let root_instance = PluginInstance {
            id: root_instance_id,
            plugin: plugin.clone(),
            parent: None,
            config: merged_config.clone(),
            metadata: JsonObject::new(),
            created_at: now,
            updated_at: now,
            created_by: owner_id,
            updated_by: owner_id,
        };

        let mut instances = HashMap::new();
        instances.insert(root_instance_id, root_instance);

        let mut frontends = HashMap::new();
        frontends.insert(plugin.clone(), frontend_code);

        let mut all_assets = HashMap::new();
        all_assets.insert(plugin, assets);

        let (ws_tx, _) = broadcast::channel(256);

        let state = Arc::new(Self {
            tenant_id,
            root_instance_id,
            personas,
            scenario: RwLock::new(initial_scenario),
            instances: RwLock::new(instances),
            objects: RwLock::new(HashMap::new()),
            live: Mutex::new(SandboxLiveStore::default()),
            frontends: RwLock::new(frontends),
            assets: RwLock::new(all_assets),
            installed: RwLock::new(HashMap::new()),
            surfaces: RwLock::new(HashMap::new()),
            build_error: RwLock::new(None),
            generation: RwLock::new(1),
            last_built_at: RwLock::new(now),
            rpc_logs: RwLock::new(VecDeque::new()),
            event_logs: RwLock::new(VecDeque::new()),
            error_logs: RwLock::new(VecDeque::new()),
            agent_sessions: RwLock::new(VecDeque::new()),
            agent_auto_reply: RwLock::new(false),
            ws_tx,
            initial_config: merged_config,
            seed,
        });

        state.apply_seed();

        state
    }

    pub fn register_plugin_assets(
        &self,
        name: PluginName,
        frontend_code: String,
        assets: HashMap<String, Vec<u8>>,
    ) {
        self.frontends
            .write()
            .expect("frontends lock")
            .insert(name.clone(), frontend_code);

        self.assets
            .write()
            .expect("assets lock")
            .insert(name, assets);
    }

    pub fn register_installed_plugin(
        &self,
        name: PluginName,
        version: PluginVersion,
        display_name: Option<String>,
        description: Option<String>,
        config_schema: Option<Value>,
    ) {
        self.installed.write().expect("installed lock").insert(
            name.clone(),
            InstalledPluginSummary {
                name,
                version,
                display_name,
                description,
                config_schema,
            },
        );
    }

    pub fn frontend_for(&self, name: &PluginName) -> Option<String> {
        self.frontends
            .read()
            .expect("frontends lock")
            .get(name)
            .cloned()
    }

    pub fn version_for(&self, name: &PluginName) -> Option<PluginVersion> {
        self.installed
            .read()
            .expect("installed lock")
            .get(name)
            .map(|plugin| plugin.version.clone())
    }

    pub fn resolve_persona(&self, handle_or_id: &str) -> Option<&SandboxPersona> {
        let needle = handle_or_id.trim().to_ascii_lowercase();

        self.personas.iter().find(|persona| {
            persona.handle == needle
                || persona
                    .profile
                    .user_id
                    .to_string()
                    .eq_ignore_ascii_case(&needle)
                || persona
                    .profile
                    .display_name
                    .to_ascii_lowercase()
                    .contains(&needle)
        })
    }

    pub fn active_persona(&self) -> &SandboxPersona {
        let handle = self.scenario.read().expect("scenario lock").user.clone();

        self.resolve_persona(&handle).unwrap_or(&self.personas[0])
    }

    pub fn root_instance(&self) -> PluginInstance {
        self.instances
            .read()
            .expect("instances lock")
            .get(&self.root_instance_id)
            .cloned()
            .expect("root instance exists")
    }

    pub fn update_root_plugin(&self, plugin: PluginName) {
        if let Some(root) = self
            .instances
            .write()
            .expect("instances lock")
            .get_mut(&self.root_instance_id)
        {
            root.plugin = plugin;
            root.updated_at = Utc::now();
        }
    }

    pub fn record_rpc(&self, entry: RpcLogEntry) {
        push_bounded(&self.rpc_logs, entry);
    }

    pub fn record_event(&self, entry: EventLogEntry) {
        let _ = self.ws_tx.send(DevWsMessage::PluginEvent {
            instance_id: entry.instance_id.clone(),
            name: entry.name.clone(),
            payload: entry.payload.clone(),
        });

        push_bounded(&self.event_logs, entry);
    }

    pub fn record_error(&self, source: impl Into<String>, message: impl Into<String>) {
        push_bounded(
            &self.error_logs,
            RuntimeErrorEntry {
                timestamp: Utc::now(),
                source: source.into(),
                message: message.into(),
            },
        );
    }

    fn apply_seed(&self) {
        let Some(seed) = &self.seed else {
            return;
        };

        let owner_id = self.personas[0].profile.user_id;
        let now = Utc::now();

        self.insert_seed_objects(self.root_instance_id, &seed.objects, owner_id, now);

        for child in &seed.children {
            let Ok(name) = child.name.clone().try_into() else {
                continue;
            };

            let child_id = PluginInstanceId::from(child.id.unwrap_or_else(Uuid::new_v4));

            let instance = PluginInstance {
                id: child_id,
                plugin: name,
                parent: Some(self.root_instance_id),
                config: child.config.clone(),
                metadata: child.metadata.clone(),
                created_at: now,
                updated_at: now,
                created_by: owner_id,
                updated_by: owner_id,
            };

            self.instances
                .write()
                .expect("instances lock")
                .insert(child_id, instance);

            self.insert_seed_objects(child_id, &child.objects, owner_id, now);
        }
    }

    fn insert_seed_objects(
        &self,
        instance_id: PluginInstanceId,
        seed_objects: &[SeedObject],
        default_actor: UserId,
        now: DateTime<Utc>,
    ) {
        let mut all = self.objects.write().expect("objects lock");
        let bucket = all.entry(instance_id).or_default();

        for item in seed_objects {
            let Ok(collection) = CollectionKey::new(&item.collection_key) else {
                continue;
            };

            let range_key = match &item.range_key {
                Some(rk) => match RangeKey::new(rk) {
                    Ok(key) => Some(key),
                    Err(_) => continue,
                },
                None => None,
            };

            let actor = item
                .created_by
                .as_deref()
                .and_then(|who| self.resolve_persona(who))
                .map(|persona| persona.profile.user_id)
                .unwrap_or(default_actor);

            let map_key = (
                collection.as_str().to_owned(),
                range_key.as_ref().map(|r| r.as_str().to_owned()),
            );

            bucket.insert(
                map_key,
                Object {
                    key: CompositeKey::new(collection, range_key),
                    revision: 1,
                    created_at: now,
                    updated_at: None,
                    created_by: actor,
                    updated_by: actor,
                    value: item.value.clone(),
                },
            );
        }
    }

    pub fn reset(&self) {
        let plugin = self.root_instance().plugin;
        let owner_id = self.personas[0].profile.user_id;
        let now = Utc::now();

        let root_instance = PluginInstance {
            id: self.root_instance_id,
            plugin,
            parent: None,
            config: self.initial_config.clone(),
            metadata: JsonObject::new(),
            created_at: now,
            updated_at: now,
            created_by: owner_id,
            updated_by: owner_id,
        };

        {
            let mut instances = self.instances.write().expect("instances lock");
            instances.clear();
            instances.insert(self.root_instance_id, root_instance);
        }

        self.objects.write().expect("objects lock").clear();
        self.live.lock().expect("live lock").clear();
        self.surfaces.write().expect("surfaces lock").clear();
        self.rpc_logs.write().expect("rpc logs lock").clear();
        self.event_logs.write().expect("event logs lock").clear();
        self.error_logs.write().expect("error logs lock").clear();
        self.agent_sessions
            .write()
            .expect("agent sessions lock")
            .clear();

        self.apply_seed();

        let next_gen = {
            let mut generation = self.generation.write().expect("generation lock");
            *generation += 1;
            *generation
        };

        let _ = self.ws_tx.send(DevWsMessage::Reload {
            generation: next_gen,
            target: "reset".to_owned(),
            plugin_name: None,
        });
    }
}

/// Scoped [`CanopyPluginRuntime`] implementation backed by [`SandboxState`].
pub struct SandboxPluginRuntime {
    state: Arc<SandboxState>,
    cache: Arc<SandboxPluginCache>,
    instance_id: PluginInstanceId,
    actor_id: UserId,
    describer: Arc<dyn canopy_services::rpc::PluginDescriber>,
}

impl SandboxPluginRuntime {
    pub fn new(
        state: Arc<SandboxState>,
        cache: Arc<SandboxPluginCache>,
        instance_id: PluginInstanceId,
        actor_id: UserId,
        describer: Arc<dyn canopy_services::rpc::PluginDescriber>,
    ) -> Self {
        Self {
            state,
            cache,
            instance_id,
            actor_id,
            describer,
        }
    }
}

#[async_trait]
impl CanopyPluginRuntime for SandboxPluginRuntime {
    async fn put_object(&self, object: Put) -> Result<Object, PluginRuntimeError> {
        let mut all = self.state.objects.write().expect("objects lock");
        let bucket = all.entry(self.instance_id).or_default();

        let map_key = (
            object.key.collection_key.as_str().to_owned(),
            object.key.range_key.as_ref().map(|r| r.as_str().to_owned()),
        );

        let now = Utc::now();

        let stored = match bucket.get(&map_key) {
            Some(existing) => Object {
                key: object.key,
                revision: existing.revision + 1,
                created_at: existing.created_at,
                updated_at: Some(now),
                created_by: existing.created_by,
                updated_by: self.actor_id,
                value: object.value,
            },
            None => Object {
                key: object.key,
                revision: 1,
                created_at: now,
                updated_at: None,
                created_by: self.actor_id,
                updated_by: self.actor_id,
                value: object.value,
            },
        };

        bucket.insert(map_key, stored.clone());

        Ok(stored)
    }

    async fn get_object(&self, key: CompositeKey) -> Result<Option<Object>, PluginRuntimeError> {
        let all = self.state.objects.read().expect("objects lock");

        let map_key = (
            key.collection_key.as_str().to_owned(),
            key.range_key.as_ref().map(|r| r.as_str().to_owned()),
        );

        Ok(all
            .get(&self.instance_id)
            .and_then(|bucket| bucket.get(&map_key))
            .cloned())
    }

    async fn query_objects(&self, query: Query) -> Result<ObjectPage, PluginRuntimeError> {
        let all = self.state.objects.read().expect("objects lock");
        let collection = query.collection_key.as_str();

        let mut matched: Vec<Object> = all
            .get(&self.instance_id)
            .into_iter()
            .flat_map(|bucket| bucket.values())
            .filter(|obj| obj.key.collection_key.as_str() == collection)
            .filter(|obj| {
                let Some(range) = &query.range else {
                    return true;
                };

                let Some(rk) = obj.key.range_key.as_ref().map(|k| k.as_str()) else {
                    return false;
                };

                if let Some(start) = &range.start
                    && rk < start.as_str()
                {
                    return false;
                }

                if let Some(end) = &range.end
                    && rk >= end.as_str()
                {
                    return false;
                }

                true
            })
            .cloned()
            .collect();

        matched.sort_by(|a, b| {
            let ord = a.key.range_key.cmp(&b.key.range_key);

            match query.direction {
                Direction::Asc => ord,
                Direction::Desc => ord.reverse(),
            }
        });

        if let Some(cursor) = &query.after {
            matched.retain(|obj| match query.direction {
                Direction::Asc => obj.key.range_key > cursor.range_key,
                Direction::Desc => obj.key.range_key < cursor.range_key,
            });
        }

        let limit = usize::from(query.limit.get());
        let has_more = matched.len() > limit;
        matched.truncate(limit);

        let next = if has_more {
            matched.last().map(ObjectCursor::from)
        } else {
            None
        };

        Ok(ObjectPage {
            objects: matched,
            next,
        })
    }

    async fn delete_object(&self, key: CompositeKey) -> Result<Option<Object>, PluginRuntimeError> {
        let mut all = self.state.objects.write().expect("objects lock");

        let map_key = (
            key.collection_key.as_str().to_owned(),
            key.range_key.as_ref().map(|r| r.as_str().to_owned()),
        );

        Ok(all
            .get_mut(&self.instance_id)
            .and_then(|bucket| bucket.remove(&map_key)))
    }

    async fn create_instance(
        &self,
        instance: NewPluginInstance,
    ) -> Result<PluginInstance, PluginRuntimeError> {
        let now = Utc::now();
        let id = PluginInstanceId::from(Uuid::new_v4());

        let created = PluginInstance {
            id,
            plugin: instance.plugin,
            parent: Some(self.instance_id),
            config: instance.config,
            metadata: instance.metadata,
            created_at: now,
            updated_at: now,
            created_by: self.actor_id,
            updated_by: self.actor_id,
        };

        self.state
            .instances
            .write()
            .expect("instances lock")
            .insert(id, created.clone());

        Ok(created)
    }

    async fn list_children(&self, query: ChildQuery) -> Result<ChildPage, PluginRuntimeError> {
        let instances = self.state.instances.read().expect("instances lock");

        let mut children: Vec<PluginInstance> = instances
            .values()
            .filter(|inst| inst.parent == Some(self.instance_id))
            .filter(|inst| {
                query
                    .plugin
                    .as_ref()
                    .is_none_or(|name| inst.plugin == *name)
            })
            .cloned()
            .collect();

        children.sort_by(|a, b| a.created_at.cmp(&b.created_at).then(a.id.cmp(&b.id)));

        if let Some(after) = query.after {
            children.retain(|inst| (inst.created_at, inst.id) > (after.created_at, after.id));
        }

        let limit = usize::from(query.limit.get());
        let has_more = children.len() > limit;
        children.truncate(limit);

        let next = if has_more {
            children.last().map(ChildCursor::from)
        } else {
            None
        };

        Ok(ChildPage { children, next })
    }

    async fn get_child_instance(
        &self,
        id: PluginInstanceId,
    ) -> Result<Option<PluginInstance>, PluginRuntimeError> {
        let instances = self.state.instances.read().expect("instances lock");

        Ok(instances
            .get(&id)
            .filter(|inst| inst.parent == Some(self.instance_id))
            .cloned())
    }

    async fn delete_child_instance(
        &self,
        id: PluginInstanceId,
    ) -> Result<Option<PluginInstance>, PluginRuntimeError> {
        let mut instances = self.state.instances.write().expect("instances lock");

        let is_child = instances
            .get(&id)
            .is_some_and(|inst| inst.parent == Some(self.instance_id));

        if !is_child {
            return Ok(None);
        }

        let removed = instances.remove(&id);
        drop(instances);

        if removed.is_some() {
            self.state
                .objects
                .write()
                .expect("objects lock")
                .remove(&id);

            let live_messages = self
                .state
                .live
                .lock()
                .expect("live lock")
                .delete_for_instance(id);

            for message in live_messages {
                let _ = self.state.ws_tx.send(message);
            }
        }

        Ok(removed)
    }

    async fn update_metadata(
        &self,
        patch: JsonObject,
    ) -> Result<PluginInstance, PluginRuntimeError> {
        let mut instances = self.state.instances.write().expect("instances lock");

        let instance = instances.get_mut(&self.instance_id).ok_or_else(|| {
            PluginRuntimeError::InvalidArgument("plugin instance not found".into())
        })?;

        merge_json_object(&mut instance.metadata, patch);
        instance.updated_at = Utc::now();
        instance.updated_by = self.actor_id;

        Ok(instance.clone())
    }

    async fn update_child_config(
        &self,
        id: PluginInstanceId,
        patch: JsonObject,
    ) -> Result<PluginInstance, PluginRuntimeError> {
        let mut instances = self.state.instances.write().expect("instances lock");

        let instance = instances
            .get_mut(&id)
            .filter(|inst| inst.parent == Some(self.instance_id))
            .ok_or_else(|| {
                PluginRuntimeError::InvalidArgument("child instance not found".into())
            })?;

        merge_json_object(&mut instance.config, patch);
        instance.updated_at = Utc::now();
        instance.updated_by = self.actor_id;

        Ok(instance.clone())
    }

    async fn update_child_access_policy(
        &self,
        id: PluginInstanceId,
        _policy: PluginPolicy,
    ) -> Result<PluginInstance, PluginRuntimeError> {
        let instances = self.state.instances.read().expect("instances lock");

        instances
            .get(&id)
            .filter(|inst| inst.parent == Some(self.instance_id))
            .cloned()
            .ok_or_else(|| PluginRuntimeError::InvalidArgument("child instance not found".into()))
    }

    async fn create_agent_session(
        &self,
        session: NewAgentSession,
    ) -> Result<AcpSessionId, PluginRuntimeError> {
        let id = AcpSessionId::from(Uuid::new_v4());
        let agent_id_str = session.agent_id.to_string();

        let agent_handle = self
            .state
            .resolve_persona(&agent_id_str)
            .map(|p| p.handle.clone())
            .unwrap_or_else(|| agent_id_str.clone());

        let subscriptions = session
            .subscriptions
            .iter()
            .map(|sub| sub.event_name.clone().unwrap_or_else(|| "*".to_owned()))
            .collect();

        let captured = CapturedAgentSession {
            session_id: id.to_string(),
            timestamp: Utc::now(),
            instance_id: self.instance_id.to_string(),
            agent_id: agent_id_str,
            agent_handle,
            prompt: session.prompt,
            context: session.context,
            subscriptions,
        };

        push_bounded(&self.state.agent_sessions, captured.clone());

        let _ = self
            .state
            .ws_tx
            .send(DevWsMessage::AgentSession { session: captured });

        Ok(id)
    }

    async fn get_user(&self, id: UserId) -> Result<Option<UserProfile>, PluginRuntimeError> {
        Ok(self
            .state
            .personas
            .iter()
            .find(|persona| persona.profile.user_id == id)
            .map(|persona| persona.profile.clone()))
    }

    async fn get_users(&self, ids: Vec<UserId>) -> Result<Vec<UserProfile>, PluginRuntimeError> {
        Ok(self
            .state
            .personas
            .iter()
            .filter(|persona| ids.contains(&persona.profile.user_id))
            .map(|persona| persona.profile.clone())
            .collect())
    }

    async fn list_users(
        &self,
        query: InstanceUserQuery,
    ) -> Result<InstanceUserProfilePage, PluginRuntimeError> {
        let needle = query
            .query
            .as_deref()
            .map(|q| q.trim().to_ascii_lowercase())
            .filter(|q| !q.is_empty());

        let mut users: Vec<UserProfile> = self
            .state
            .personas
            .iter()
            .map(|persona| &persona.profile)
            .filter(|user| query.include_inactive || user.status == UserStatus::Active)
            .filter(|user| query.kinds.is_empty() || query.kinds.contains(&user.kind))
            .filter(|user| {
                let Some(q) = &needle else {
                    return true;
                };

                user.display_name.to_ascii_lowercase().contains(q)
                    || user
                        .email
                        .as_deref()
                        .is_some_and(|e| e.to_ascii_lowercase().contains(q))
                    || user
                        .description
                        .as_deref()
                        .is_some_and(|d| d.to_ascii_lowercase().contains(q))
            })
            .cloned()
            .collect();

        users.sort_by(|a, b| {
            a.display_name
                .cmp(&b.display_name)
                .then(a.user_id.cmp(&b.user_id))
        });

        if let Some(after) = &query.after {
            users.retain(|u| (&u.display_name, u.user_id) > (&after.display_name, after.id));
        }

        let limit = usize::from(query.limit.get());
        let has_more = users.len() > limit;
        users.truncate(limit);

        let next = if has_more {
            users.last().map(|u| InstanceUserCursor {
                display_name: u.display_name.clone(),
                id: u.user_id,
            })
        } else {
            None
        };

        Ok(InstanceUserProfilePage { users, next })
    }

    async fn describe_plugin(
        &self,
        name: PluginName,
    ) -> Result<Option<canopy_protocol::PluginApiManifest>, PluginRuntimeError> {
        let digest = self.cache.digest_for(&name);

        match self.describer.describe(&digest).await {
            Ok(data) => Ok(Some((*data.value).clone())),
            Err(_) => Ok(None),
        }
    }

    async fn list_installed_plugins(
        &self,
    ) -> Result<Vec<InstalledPluginSummary>, PluginRuntimeError> {
        let installed = self.state.installed.read().expect("installed lock");
        let mut list: Vec<InstalledPluginSummary> = installed.values().cloned().collect();

        list.sort_by(|a, b| {
            let label_a = a
                .display_name
                .as_deref()
                .unwrap_or(a.name.as_str())
                .to_ascii_lowercase();
            let label_b = b
                .display_name
                .as_deref()
                .unwrap_or(b.name.as_str())
                .to_ascii_lowercase();

            label_a.cmp(&label_b).then_with(|| a.name.cmp(&b.name))
        });

        Ok(list)
    }

    async fn create_live_object(
        &self,
        input: NewLiveObjectInput,
    ) -> Result<LiveObjectRecord, PluginRuntimeError> {
        let mut live = self.state.live.lock().expect("live lock");

        live.create(self.instance_id, self.actor_id, input)
    }

    async fn get_or_create_live_object(
        &self,
        input: NewNamedLiveObjectInput,
    ) -> Result<LiveObjectRecord, PluginRuntimeError> {
        let mut live = self.state.live.lock().expect("live lock");

        live.get_or_create(self.instance_id, self.actor_id, input)
    }

    async fn get_live_object(
        &self,
        id: LiveObjectId,
    ) -> Result<Option<LiveObjectRecord>, PluginRuntimeError> {
        let live = self.state.live.lock().expect("live lock");

        Ok(live.get(self.instance_id, id))
    }

    async fn get_live_object_by_name(
        &self,
        name: LiveObjectName,
    ) -> Result<Option<LiveObjectRecord>, PluginRuntimeError> {
        let live = self.state.live.lock().expect("live lock");

        Ok(live.get_by_name(self.instance_id, &name))
    }

    async fn list_live_objects(
        &self,
        query: LiveObjectQuery,
    ) -> Result<LiveObjectPage, PluginRuntimeError> {
        let live = self.state.live.lock().expect("live lock");

        Ok(live.list(self.instance_id, query))
    }

    async fn delete_live_object(
        &self,
        id: LiveObjectId,
    ) -> Result<Option<LiveObjectRecord>, PluginRuntimeError> {
        let (removed, messages) = {
            let mut live = self.state.live.lock().expect("live lock");

            live.delete(self.instance_id, id)
        };

        for message in messages {
            let _ = self.state.ws_tx.send(message);
        }

        Ok(removed)
    }

    async fn read_live_object(
        &self,
        id: LiveObjectId,
    ) -> Result<Option<LiveObjectReadResult>, PluginRuntimeError> {
        let live = self.state.live.lock().expect("live lock");

        Ok(live.read(self.instance_id, id))
    }

    async fn mutate_live_object(
        &self,
        id: LiveObjectId,
        ops: Vec<LiveOp>,
    ) -> Result<LiveObjectMutateResult, PluginRuntimeError> {
        let (result, messages) = {
            let mut live = self.state.live.lock().expect("live lock");

            live.mutate_from_server(self.instance_id, self.actor_id, id, &ops)?
        };

        for message in messages {
            let _ = self.state.ws_tx.send(message);
        }

        Ok(result)
    }
}

pub fn user_profile_to_wire(user: &UserProfile) -> UserProfileWire {
    UserProfileWire {
        id: user.user_id.to_string(),
        kind: match user.kind {
            UserKind::Human => UserKindWire::Human,
            UserKind::ServiceAccount => UserKindWire::ServiceAccount,
            UserKind::Agent => UserKindWire::Agent,
        },
        role: match user.role {
            UserRole::Member => UserRoleWire::Member,
            UserRole::Admin => UserRoleWire::Admin,
            UserRole::Owner => UserRoleWire::Owner,
        },
        status: match user.status {
            UserStatus::Active => UserStatusWire::Active,
            UserStatus::Inactive => UserStatusWire::Inactive,
        },
        display_name: user.display_name.clone(),
        email: user.email.clone(),
        description: user.description.clone(),
    }
}

fn merge_json_object(target: &mut JsonObject, patch: JsonObject) {
    for (key, value) in patch {
        if value.is_null() {
            target.remove(&key);
        } else {
            target.insert(key, value);
        }
    }
}

fn push_bounded<T>(queue: &RwLock<VecDeque<T>>, item: T) {
    let mut guard = queue.write().expect("log queue lock");

    if guard.len() >= MAX_LOG_ENTRIES {
        guard.pop_front();
    }

    guard.push_back(item);
}

fn default_personas() -> Vec<SandboxPersona> {
    vec![
        SandboxPersona {
            handle: "alice".to_owned(),
            profile: UserProfile {
                user_id: UserId::from(Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_0001)),
                kind: UserKind::Human,
                role: UserRole::Owner,
                status: UserStatus::Active,
                display_name: "Alice Anderson".to_owned(),
                email: Some("alice@sandbox.local".to_owned()),
                description: None,
            },
        },
        SandboxPersona {
            handle: "bob".to_owned(),
            profile: UserProfile {
                user_id: UserId::from(Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_0002)),
                kind: UserKind::Human,
                role: UserRole::Member,
                status: UserStatus::Active,
                display_name: "Bob Baker".to_owned(),
                email: Some("bob@sandbox.local".to_owned()),
                description: None,
            },
        },
        SandboxPersona {
            handle: "charlie".to_owned(),
            profile: UserProfile {
                user_id: UserId::from(Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_0003)),
                kind: UserKind::Human,
                role: UserRole::Member,
                status: UserStatus::Active,
                display_name: "Charlie Chen".to_owned(),
                email: Some("charlie@sandbox.local".to_owned()),
                description: None,
            },
        },
        SandboxPersona {
            handle: "coder".to_owned(),
            profile: UserProfile {
                user_id: UserId::from(Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_0010)),
                kind: UserKind::Agent,
                role: UserRole::Member,
                status: UserStatus::Active,
                display_name: "Coder".to_owned(),
                email: None,
                description: Some("Simulated software engineering agent".to_owned()),
            },
        },
        SandboxPersona {
            handle: "reviewer".to_owned(),
            profile: UserProfile {
                user_id: UserId::from(Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_0011)),
                kind: UserKind::Agent,
                role: UserRole::Member,
                status: UserStatus::Active,
                display_name: "Reviewer".to_owned(),
                email: None,
                description: Some("Simulated code review agent".to_owned()),
            },
        },
    ]
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU16;

    use serde_json::json;

    use super::*;

    #[tokio::test]
    async fn sandbox_runtime_supports_object_crud_queries_and_users() {
        let plugin: PluginName = "@acme/test".parse().unwrap();

        let state = SandboxState::new(
            plugin,
            JsonObject::new(),
            String::new(),
            HashMap::new(),
            None,
        );

        let alice = state.active_persona().profile.user_id;
        let cache = Arc::new(SandboxPluginCache::new());
        let describer = Arc::new(canopy_plugin_executor_quickjs::QuickJsPluginExecutor::new(
            cache.clone(),
            canopy_plugin_executor_quickjs::QuickJsExecutorConfig::default(),
        ));
        let runtime = SandboxPluginRuntime::new(
            state.clone(),
            cache,
            state.root_instance_id,
            alice,
            describer,
        );

        for (rk, label) in [("001", "first"), ("002", "second"), ("003", "third")] {
            runtime
                .put_object(Put {
                    key: CompositeKey::new(
                        CollectionKey::new("items").unwrap(),
                        Some(RangeKey::new(rk).unwrap()),
                    ),
                    value: json!({ "label": label }),
                })
                .await
                .unwrap();
        }

        let page1 = runtime
            .query_objects(Query {
                collection_key: CollectionKey::new("items").unwrap(),
                range: None,
                after: None,
                limit: NonZeroU16::new(2).unwrap(),
                direction: Direction::Desc,
            })
            .await
            .unwrap();

        assert_eq!(page1.objects.len(), 2);
        assert_eq!(page1.objects[0].value["label"], "third");
        assert_eq!(page1.objects[1].value["label"], "second");
        assert!(page1.next.is_some());

        let page2 = runtime
            .query_objects(Query {
                collection_key: CollectionKey::new("items").unwrap(),
                range: None,
                after: page1.next,
                limit: NonZeroU16::new(2).unwrap(),
                direction: Direction::Desc,
            })
            .await
            .unwrap();

        assert_eq!(page2.objects.len(), 1);
        assert_eq!(page2.objects[0].value["label"], "first");
        assert!(page2.next.is_none());

        let users = runtime
            .list_users(InstanceUserQuery {
                query: Some("coder".to_owned()),
                kinds: vec![UserKind::Agent],
                include_inactive: false,
                after: None,
                limit: NonZeroU16::new(10).unwrap(),
            })
            .await
            .unwrap();

        assert_eq!(users.users.len(), 1);
        assert_eq!(users.users[0].display_name, "Coder");
    }

    #[tokio::test]
    async fn sandbox_seed_prepopulates_and_reapplies_on_reset() {
        let plugin: PluginName = "@acme/test".parse().unwrap();

        let seed: SandboxSeed = serde_json::from_value(json!({
            "objects": [
                { "collectionKey": "notes", "rangeKey": "n1", "value": { "text": "seeded" } }
            ],
            "children": [
                { "name": "@canopy/plugin-todo", "metadata": { "name": "Tasks" } }
            ]
        }))
        .unwrap();

        let state = SandboxState::new(
            plugin,
            JsonObject::new(),
            String::new(),
            HashMap::new(),
            Some(seed),
        );

        assert_eq!(state.instances.read().unwrap().len(), 2);
        assert_eq!(
            state
                .objects
                .read()
                .unwrap()
                .get(&state.root_instance_id)
                .unwrap()
                .len(),
            1
        );

        state.reset();

        assert_eq!(state.instances.read().unwrap().len(), 2);
        assert_eq!(
            state
                .objects
                .read()
                .unwrap()
                .get(&state.root_instance_id)
                .unwrap()
                .len(),
            1
        );
    }
}

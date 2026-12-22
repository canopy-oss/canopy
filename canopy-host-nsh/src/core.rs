use std::collections::HashMap;

use canopy_client::{
    CanopyClient, HostBusEvent, HostLinkState, IdempotencyKey, Profile, ProfileName, ServerOrigin,
    api_types,
};
use canopy_plugin::host::{
    HOST_EVENT_LINK_STATE, HOST_EVENT_PLUGIN, HostLinkStatePayload, HostLinkStateWire,
    PluginEventPayload,
};
use canopy_protocol::{PluginIdentity, PluginInstanceId, PluginName, PluginVersion};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::{
    HostThemePreset, ShellMode, ShellProfileStatus, ShellProfileSummary, ShellState, ThemeId,
};

/// Identity metadata for a mounted plugin surface.
#[derive(Debug, Clone)]
pub struct MountedPluginMeta {
    pub instance_id: PluginInstanceId,
    pub name: PluginName,
    pub version: PluginVersion,
}

impl MountedPluginMeta {
    pub fn identity(&self) -> PluginIdentity {
        PluginIdentity::new(self.name.clone(), self.version.clone())
    }
}

impl TryFrom<api_types::PluginInstance> for MountedPluginMeta {
    type Error = String;

    fn try_from(root: api_types::PluginInstance) -> Result<Self, Self::Error> {
        let name = PluginName::try_from(root.name).map_err(|err| err.to_string())?;
        let version = PluginVersion::try_from(root.version).map_err(|err| err.to_string())?;

        Ok(Self {
            instance_id: root.instance_id.into(),
            name,
            version,
        })
    }
}

/// Active OAuth consent prompt state shown by the shell UI.
#[derive(Debug, Clone)]
pub struct ConsentPrompt {
    pub client: String,
    pub scopes: Vec<String>,
}

/// Per-profile session state shared across native and web NSH hosts.
pub struct ProfileSession {
    pub profile: Profile,
    pub status: ShellProfileStatus,
    pub error: Option<String>,
    pub client: Option<CanopyClient>,
    pub root_meta: Option<MountedPluginMeta>,
    pub root_surface_id: Option<String>,
}

impl ProfileSession {
    pub fn new(profile: Profile, status: ShellProfileStatus) -> Self {
        Self {
            profile,
            status,
            error: None,
            client: None,
            root_meta: None,
            root_surface_id: None,
        }
    }

    pub fn summary(&self) -> ShellProfileSummary {
        let label = self
            .profile
            .label
            .clone()
            .unwrap_or_else(|| self.profile.name.to_string());

        ShellProfileSummary {
            name: self.profile.name.to_string(),
            server: self.profile.server.as_str().to_owned(),
            label,
            status: self.status,
        }
    }
}

/// One mounted plugin surface tracked by [`HostCore`].
pub struct SurfaceEntry<S> {
    pub profile: ProfileName,
    pub parent_surface_id: Option<String>,
    pub meta: MountedPluginMeta,
    pub payload: S,
}

/// Shared multi-profile ViewModel and surface tree driving both native/TUI and web NSH hosts.
pub struct HostCore<S> {
    pub theme_id: ThemeId,
    pub fixed_server: bool,
    pub profile_order: Vec<ProfileName>,
    pub sessions: HashMap<ProfileName, ProfileSession>,
    pub selected_profile: Option<ProfileName>,
    pub add_profile_error: Option<String>,
    pub consent: Option<ConsentPrompt>,
    surfaces: HashMap<String, SurfaceEntry<S>>,
}

impl<S> HostCore<S> {
    pub fn new(fixed_server: bool) -> Self {
        Self {
            theme_id: ThemeId::default(),
            fixed_server,
            profile_order: Vec::new(),
            sessions: HashMap::new(),
            selected_profile: None,
            add_profile_error: None,
            consent: None,
            surfaces: HashMap::new(),
        }
    }

    pub fn next_surface_id(profile: &ProfileName, instance_id: PluginInstanceId) -> String {
        format!("{profile}:{instance_id}:{}", Uuid::new_v4())
    }

    pub fn set_initial_profiles(
        &mut self,
        profiles: Vec<Profile>,
        preferred_selected: Option<ProfileName>,
    ) -> Vec<ProfileName> {
        let names: Vec<ProfileName> = profiles.iter().map(|p| p.name.clone()).collect();

        let selected = preferred_selected
            .filter(|name| names.contains(name))
            .or_else(|| names.first().cloned());

        for profile in profiles {
            let name = profile.name.clone();
            self.profile_order.push(name.clone());
            self.sessions.insert(
                name,
                ProfileSession::new(profile, ShellProfileStatus::Loading),
            );
        }

        self.selected_profile = selected;
        names
    }

    pub fn upsert_loading_profile(&mut self, profile: Profile) {
        let name = profile.name.clone();

        if !self.sessions.contains_key(&name) {
            self.profile_order.push(name.clone());
        }

        self.remove_profile_surfaces(&name);
        self.sessions.insert(
            name.clone(),
            ProfileSession::new(profile, ShellProfileStatus::Loading),
        );
        self.selected_profile = Some(name);
        self.add_profile_error = None;
    }

    pub fn select_profile(&mut self, name: ProfileName) -> bool {
        if !self.sessions.contains_key(&name) {
            return false;
        }

        self.selected_profile = Some(name);
        self.add_profile_error = None;
        true
    }

    pub fn begin_add_profile(&mut self) {
        self.selected_profile = None;
        self.add_profile_error = None;
    }

    pub fn set_theme(&mut self, theme_id: ThemeId) -> HostThemePreset {
        self.theme_id = theme_id;
        theme_id.preset()
    }

    pub fn mark_signed_out(&mut self, name: &ProfileName, error: Option<String>) -> bool {
        let Some(session) = self.sessions.get_mut(name) else {
            return false;
        };

        session.status = ShellProfileStatus::SignedOut;
        session.error = error;
        session.client = None;
        session.root_meta = None;
        session.root_surface_id = None;

        self.remove_profile_surfaces(name);
        true
    }

    pub fn take_selected_for_logout(&mut self) -> Option<(ProfileName, Option<CanopyClient>)> {
        let name = self.selected_profile.clone()?;
        let session = self.sessions.get_mut(&name)?;

        let client = session.client.take();

        session.status = ShellProfileStatus::SignedOut;
        session.error = None;
        session.root_meta = None;
        session.root_surface_id = None;

        self.remove_profile_surfaces(&name);

        Some((name, client))
    }

    pub fn surface(&self, surface_id: &str) -> Option<&SurfaceEntry<S>> {
        self.surfaces.get(surface_id)
    }

    pub fn surface_mut(&mut self, surface_id: &str) -> Option<&mut SurfaceEntry<S>> {
        self.surfaces.get_mut(surface_id)
    }

    pub fn surfaces(&self) -> impl Iterator<Item = &SurfaceEntry<S>> {
        self.surfaces.values()
    }

    pub fn surfaces_mut(&mut self) -> impl Iterator<Item = &mut SurfaceEntry<S>> {
        self.surfaces.values_mut()
    }

    pub fn remove_profile_surfaces(&mut self, name: &ProfileName) {
        self.surfaces.retain(|_, entry| entry.profile != *name);
    }

    pub fn rpc_target(
        &self,
        surface_id: &str,
    ) -> Result<(CanopyClient, PluginInstanceId), &'static str> {
        let surface = self
            .surfaces
            .get(surface_id)
            .ok_or("unknown plugin surface")?;

        let client = self
            .sessions
            .get(&surface.profile)
            .and_then(|session| session.client.clone())
            .ok_or("profile is not connected")?;

        Ok((client, surface.meta.instance_id))
    }

    pub fn child_mount_client(
        &self,
        parent_surface_id: &str,
    ) -> Result<(ProfileName, CanopyClient), &'static str> {
        let parent = self
            .surfaces
            .get(parent_surface_id)
            .ok_or("parent surface no longer exists")?;

        let client = self
            .sessions
            .get(&parent.profile)
            .and_then(|session| session.client.clone())
            .ok_or("profile is not connected")?;

        Ok((parent.profile.clone(), client))
    }

    pub fn install_root_surface(
        &mut self,
        name: &ProfileName,
        client: CanopyClient,
        meta: MountedPluginMeta,
        surface_id: String,
        payload: S,
    ) -> bool {
        if !self.sessions.contains_key(name) {
            return false;
        }

        self.remove_profile_surfaces(name);

        self.surfaces.insert(
            surface_id.clone(),
            SurfaceEntry {
                profile: name.clone(),
                parent_surface_id: None,
                meta: meta.clone(),
                payload,
            },
        );

        let session = self.sessions.get_mut(name).expect("checked above");
        session.root_surface_id = Some(surface_id);
        session.client = Some(client);
        session.root_meta = Some(meta);
        session.status = ShellProfileStatus::Ready;
        session.error = None;

        true
    }

    pub fn install_child_surface(
        &mut self,
        profile: &ProfileName,
        parent_surface_id: &str,
        meta: MountedPluginMeta,
        surface_id: String,
        payload: S,
    ) -> Result<(), &'static str> {
        let parent_still_valid = self
            .surfaces
            .get(parent_surface_id)
            .is_some_and(|parent| parent.profile == *profile);

        if !parent_still_valid {
            return Err("parent surface unmounted before child finished loading");
        }

        self.surfaces.insert(
            surface_id,
            SurfaceEntry {
                profile: profile.clone(),
                parent_surface_id: Some(parent_surface_id.to_owned()),
                meta,
                payload,
            },
        );

        Ok(())
    }

    pub fn unmount_child_surface(
        &mut self,
        parent_surface_id: &str,
        target_surface_id: &str,
    ) -> bool {
        let Some(parent_profile) = self
            .surfaces
            .get(parent_surface_id)
            .map(|entry| entry.profile.clone())
        else {
            return false;
        };

        let allowed = self.surfaces.get(target_surface_id).is_some_and(|entry| {
            entry.profile == parent_profile
                && entry.parent_surface_id.as_deref() == Some(parent_surface_id)
        });

        if !allowed {
            return false;
        }

        let to_remove = collect_surface_subtree(
            &self.surfaces,
            |entry| entry.parent_surface_id.as_deref(),
            target_surface_id,
        );

        for id in to_remove {
            self.surfaces.remove(&id);
        }

        true
    }

    pub fn build_shell_state(&self) -> ShellState {
        let profiles: Vec<ShellProfileSummary> = self
            .profile_order
            .iter()
            .filter_map(|name| self.sessions.get(name).map(ProfileSession::summary))
            .collect();

        if let Some(consent) = &self.consent {
            let mut shell = ShellState::new(ShellMode::Consent, self.theme_id, "");
            shell.fixed_server = self.fixed_server;
            shell.profiles = profiles;
            shell.selected_profile = self.selected_profile.as_ref().map(ToString::to_string);
            shell.consent_client = Some(consent.client.clone());
            shell.consent_scopes = consent.scopes.clone();
            return shell;
        }

        let selected = self
            .selected_profile
            .as_ref()
            .and_then(|name| self.sessions.get(name));

        let (mode, user_label, error) = match selected {
            None => (
                ShellMode::Login,
                String::new(),
                self.add_profile_error.clone(),
            ),
            Some(session) => {
                let mode = match session.status {
                    ShellProfileStatus::Loading => ShellMode::Loading,
                    ShellProfileStatus::Ready => ShellMode::Ready,
                    ShellProfileStatus::SignedOut => ShellMode::Login,
                };

                let label = if self.fixed_server {
                    session
                        .profile
                        .label
                        .clone()
                        .unwrap_or_else(|| session.profile.name.to_string())
                } else {
                    session.profile.server.as_str().to_owned()
                };

                (mode, label, session.error.clone())
            }
        };

        let mut shell = ShellState::new(mode, self.theme_id, user_label);
        shell.fixed_server = self.fixed_server;
        shell.profiles = profiles;
        shell.selected_profile = self.selected_profile.as_ref().map(ToString::to_string);
        shell.error = error;

        if let Some(session) = selected {
            shell.root_surface_id = session.root_surface_id.clone();
        }

        shell
    }
}

/// Downloads a plugin's compiled UTF-8 frontend script via `client`.
pub async fn fetch_plugin_source(
    client: &CanopyClient,
    identity: &PluginIdentity,
) -> Result<String, String> {
    client
        .get_plugin_frontend(identity)
        .await
        .map_err(|err| err.to_string())?
        .ok_or_else(|| {
            format!(
                "frontend bundle not found for {}@{}",
                identity.name, identity.version
            )
        })
}

/// Parses a `canopy.rpc` host call payload and invokes it on `client` for `instance_id`.
pub async fn dispatch_rpc(
    client: &CanopyClient,
    instance_id: PluginInstanceId,
    payload: &Value,
) -> Result<Value, String> {
    let (function, data) = parse_rpc_payload(payload).map_err(ToOwned::to_owned)?;
    let id = Uuid::from(instance_id);
    let idempotency_key = IdempotencyKey::generate().into();
    let request = api_types::RpcRequest { function, data };

    client
        .api()
        .invoke_plugin(&id, &idempotency_key, &request)
        .await
        .map_err(|err| canopy_client::ClientError::from(err).to_string())?
        .into_inner()
        .into_result()
        .map_err(|err| err.to_string())
}

/// Builds the initial `host.params` map injected into a mounted plugin surface (`theme` and `linkState`).
pub fn plugin_host_params(
    theme: HostThemePreset,
    link_state: HostLinkStateWire,
) -> Map<String, Value> {
    let mut params = Map::new();
    params.insert("theme".into(), theme.to_json());
    params.insert(
        "linkState".into(),
        serde_json::to_value(link_state).expect("HostLinkStateWire serializes"),
    );

    params
}

/// Parses a `canopy.rpc` host call payload into `(function, data)`.
pub fn parse_rpc_payload(payload: &Value) -> Result<(String, Value), &'static str> {
    let function = payload
        .get("function")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned)
        .ok_or("INVALID_ARGUMENT: missing 'function' field")?;

    let data = payload.get("data").cloned().unwrap_or_else(|| json!([]));

    Ok((function, data))
}

/// Encodes a [`HostBusEvent`] into its `(channel, payload)` pair for NSH event delivery.
pub fn encode_host_bus_event(event: HostBusEvent) -> Option<(&'static str, Value)> {
    match event {
        HostBusEvent::HostLinkStateChange { state } => {
            let wire = match state {
                HostLinkState::Connected => HostLinkStateWire::Connected,
                HostLinkState::Disconnected => HostLinkStateWire::Disconnected,
            };

            let payload = HostLinkStatePayload { state: wire };

            serde_json::to_value(payload)
                .ok()
                .map(|value| (HOST_EVENT_LINK_STATE, value))
        }
        HostBusEvent::PluginEvent { event } => {
            let payload = PluginEventPayload {
                name: event.name,
                payload: event.payload,
            };

            serde_json::to_value(payload)
                .ok()
                .map(|value| (HOST_EVENT_PLUGIN, value))
        }
    }
}

/// Parses a `canopy.mountSurface` host call payload into plugin metadata.
pub fn parse_mount_surface_payload(payload: &Value) -> Result<MountedPluginMeta, &'static str> {
    let instance_id = payload
        .get("instanceId")
        .and_then(Value::as_str)
        .and_then(|raw| raw.parse::<PluginInstanceId>().ok());

    let name = payload
        .get("name")
        .and_then(Value::as_str)
        .and_then(|raw| PluginName::try_from(raw.to_owned()).ok());

    let version = payload
        .get("version")
        .and_then(Value::as_str)
        .and_then(|raw| PluginVersion::try_from(raw.to_owned()).ok());

    let (Some(instance_id), Some(name), Some(version)) = (instance_id, name, version) else {
        return Err(
            "INVALID_ARGUMENT: canopy.mountSurface requires valid instanceId, name, and version",
        );
    };

    Ok(MountedPluginMeta {
        instance_id,
        name,
        version,
    })
}

/// Parses a `canopy.unmountSurface` host call payload into a surface ID.
pub fn parse_unmount_surface_payload(payload: &Value) -> Result<String, &'static str> {
    payload
        .get("surfaceId")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .map(ToOwned::to_owned)
        .ok_or("INVALID_ARGUMENT: canopy.unmountSurface requires a non-empty surfaceId")
}

fn collect_surface_subtree<V>(
    surfaces: &HashMap<String, V>,
    parent_of: impl Fn(&V) -> Option<&str>,
    root_id: &str,
) -> Vec<String> {
    let mut to_remove = vec![root_id.to_owned()];
    let mut idx = 0;

    while idx < to_remove.len() {
        let current = to_remove[idx].clone();
        idx += 1;

        for (id, entry) in surfaces {
            if parent_of(entry) == Some(current.as_str()) && !to_remove.contains(id) {
                to_remove.push(id.clone());
            }
        }
    }

    to_remove
}

fn sanitize_profile_segment(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut last_sep = false;

    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            last_sep = false;
        } else if !last_sep && !out.is_empty() {
            out.push('-');
            last_sep = true;
        }
    }

    out.trim_matches('-').to_owned()
}

/// Derives a unique [`ProfileName`] from a server origin and tenant slug.
pub fn derive_profile_name(
    origin: &ServerOrigin,
    tenant_slug: &str,
) -> Result<ProfileName, String> {
    let parsed = url::Url::parse(origin.as_str()).map_err(|_| "Invalid server URL".to_owned())?;
    let host = parsed.host_str().unwrap_or("server");

    let server_part = match parsed.port() {
        Some(port) => format!("{host}-{port}"),
        None => host.to_owned(),
    };

    let server_seg = sanitize_profile_segment(&server_part);
    let tenant_seg = sanitize_profile_segment(tenant_slug);

    if tenant_seg.is_empty() {
        return Err("Enter a valid tenant slug".to_owned());
    }

    let mut combined = format!("{tenant_seg}-{server_seg}");

    if combined.len() > 64 {
        combined.truncate(64);
        combined = combined.trim_end_matches('-').to_owned();
    }

    combined
        .parse::<ProfileName>()
        .map_err(|err| format!("Invalid tenant slug: {err}"))
}

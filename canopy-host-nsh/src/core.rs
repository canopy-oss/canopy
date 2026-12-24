use std::collections::{BTreeSet, HashMap};

use base64::Engine as _;
use canopy_client::{
    CanopyClient, HostBusEvent, HostLinkState, IdempotencyKey, InstanceUserQuery, LiveHandleEvent,
    LiveOpenSnapshot, LiveSyncState, LiveUndoRedoOutcome, Profile, ProfileName, ServerOrigin,
    api_types,
};
use canopy_live_crdt::{LiveDiffBatch, LiveDiffOrigin, LiveOp};
use canopy_plugin::{
    host::{
        GetUsersRequest, GetUsersResponse, HOST_EVENT_LINK_STATE, HOST_EVENT_LIVE_DIFF,
        HOST_EVENT_LIVE_PRESENCE, HOST_EVENT_LIVE_STATE, HOST_EVENT_PLUGIN, HostLinkStatePayload,
        HostLinkStateWire, PluginEventPayload,
    },
    live::{
        LiveCloseRequest, LiveDiffEventPayload, LiveMutateRequest, LiveOpenRequest,
        LiveOpenResponse, LivePresenceEventPayload, LivePresenceRequest, LiveStateEventPayload,
        LiveSyncStateWire, LiveUndoRedoRequest, LiveUndoRedoResponse,
    },
    user::{
        UserCursorWire, UserKindWire, UserPageWire, UserProfileWire, UserQueryRequest,
        UserRoleWire, UserStatusWire,
    },
};
use canopy_protocol::{
    LiveObjectId, PluginIdentity, PluginInstanceId, PluginName, PluginVersion, UserId,
};
use futures::StreamExt;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::{
    ShellMode, ShellProfileStatus, ShellProfileSummary, ShellState, ShellUserSummary,
    ThemeAppearanceMode, ThemeDensity, ThemeId, ThemeRadius, ThemeSettings, clamp_font_size,
};

const MAX_USER_PHOTO_BYTES: usize = 5 * 1024 * 1024;

/// User-facing prompt shown when an active profile session expires or is revoked.
pub const SESSION_EXPIRED_MESSAGE: &str = "Your session expired. Sign in again.";

/// Error returned by a live plugin host call, flagging expired or rejected authentication.
#[derive(Debug, Clone)]
pub struct HostCallError {
    pub message: String,
    pub unauthorized: bool,
}

impl HostCallError {
    pub fn invalid_argument(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            unauthorized: false,
        }
    }
}

impl From<canopy_client::ClientError> for HostCallError {
    fn from(err: canopy_client::ClientError) -> Self {
        Self {
            unauthorized: err.is_auth_failure(),
            message: err.to_string(),
        }
    }
}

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
    pub client: Option<String>,
    pub client_host: Option<String>,
    pub redirect_host: Option<String>,
    pub redirect_is_loopback: bool,
    pub tenant_slug: Option<String>,
    pub user_display_name: Option<String>,
    pub user_email: Option<String>,
    pub scopes: Vec<String>,
    pub error: Option<String>,
}

impl ConsentPrompt {
    pub fn error(message: impl Into<String>) -> Self {
        Self {
            client: None,
            client_host: None,
            redirect_host: None,
            redirect_is_loopback: false,
            tenant_slug: None,
            user_display_name: None,
            user_email: None,
            scopes: Vec::new(),
            error: Some(message.into()),
        }
    }
}

/// Active session resources guaranteed present once a profile finishes bootstrap.
pub struct ConnectedProfile {
    pub client: CanopyClient,
    pub tenant_slug: String,
    pub current_user: UserProfileWire,
    pub current_user_photo_url: Option<String>,
    pub root_meta: MountedPluginMeta,
    pub root_surface_id: String,
}

/// Lifecycle state of a [`ProfileSession`].
pub enum ProfileSessionState {
    Loading,
    SignedOut { error: Option<String> },
    Ready(ConnectedProfile),
}

/// Per-profile session state shared across native and web NSH hosts.
pub struct ProfileSession {
    pub profile: Profile,
    pub state: ProfileSessionState,
}

impl ProfileSession {
    pub fn new(profile: Profile, state: ProfileSessionState) -> Self {
        Self { profile, state }
    }

    pub fn status(&self) -> ShellProfileStatus {
        match &self.state {
            ProfileSessionState::Loading => ShellProfileStatus::Loading,
            ProfileSessionState::SignedOut { .. } => ShellProfileStatus::SignedOut,
            ProfileSessionState::Ready(_) => ShellProfileStatus::Ready,
        }
    }

    pub fn connected(&self) -> Option<&ConnectedProfile> {
        match &self.state {
            ProfileSessionState::Ready(connected) => Some(connected),
            ProfileSessionState::Loading | ProfileSessionState::SignedOut { .. } => None,
        }
    }

    pub fn error(&self) -> Option<&str> {
        match &self.state {
            ProfileSessionState::SignedOut { error } => error.as_deref(),
            ProfileSessionState::Loading | ProfileSessionState::Ready(_) => None,
        }
    }

    pub fn summary(&self) -> ShellProfileSummary {
        let label = self
            .connected()
            .map(|connected| connected.tenant_slug.clone())
            .or_else(|| self.profile.label.clone())
            .unwrap_or_else(|| self.profile.name.to_string());

        ShellProfileSummary {
            name: self.profile.name.to_string(),
            server: self.profile.server.as_str().to_owned(),
            label,
            status: self.status(),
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
    pub theme: ThemeSettings,
    pub fixed_server: bool,
    pub profile_order: Vec<ProfileName>,
    pub sessions: HashMap<ProfileName, ProfileSession>,
    pub selected_profile: Option<ProfileName>,
    pub add_profile_error: Option<String>,
    pub consent: Option<ConsentPrompt>,
    pub rail_hidden: bool,
    surfaces: HashMap<String, SurfaceEntry<S>>,
}

impl<S> HostCore<S> {
    pub fn new(fixed_server: bool) -> Self {
        Self::with_theme(fixed_server, ThemeSettings::default())
    }

    pub fn with_theme(fixed_server: bool, theme: ThemeSettings) -> Self {
        Self {
            theme,
            fixed_server,
            profile_order: Vec::new(),
            sessions: HashMap::new(),
            selected_profile: None,
            add_profile_error: None,
            consent: None,
            rail_hidden: false,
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
                ProfileSession::new(profile, ProfileSessionState::Loading),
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
            ProfileSession::new(profile, ProfileSessionState::Loading),
        );
        self.selected_profile = Some(name);
        self.add_profile_error = None;
        self.rail_hidden = false;
    }

    pub fn select_profile(&mut self, name: ProfileName) -> bool {
        if !self.sessions.contains_key(&name) {
            return false;
        }

        self.selected_profile = Some(name);
        self.add_profile_error = None;
        self.rail_hidden = false;
        true
    }

    pub fn begin_add_profile(&mut self) {
        self.selected_profile = None;
        self.add_profile_error = None;
        self.rail_hidden = false;
    }

    pub fn update_theme(
        &mut self,
        theme_id: Option<ThemeId>,
        appearance: Option<ThemeAppearanceMode>,
        density: Option<ThemeDensity>,
        radius: Option<ThemeRadius>,
        font_size: Option<u16>,
    ) -> ThemeSettings {
        if let Some(id) = theme_id {
            self.theme.theme = id;
        }

        if let Some(mode) = appearance {
            self.theme.appearance = mode;
        }

        if let Some(d) = density {
            self.theme.density = d;
        }

        if let Some(r) = radius {
            self.theme.radius = r;
        }

        if let Some(size) = font_size {
            self.theme.font_size = clamp_font_size(size);
        }

        self.theme
    }

    pub fn mark_signed_out(&mut self, name: &ProfileName, error: Option<String>) -> bool {
        let Some(session) = self.sessions.get_mut(name) else {
            return false;
        };

        session.state = ProfileSessionState::SignedOut { error };

        self.remove_profile_surfaces(name);
        true
    }

    pub fn take_selected_for_logout(&mut self) -> Option<(ProfileName, Option<CanopyClient>)> {
        let name = self.selected_profile.clone()?;
        let session = self.sessions.get_mut(&name)?;

        let previous = std::mem::replace(
            &mut session.state,
            ProfileSessionState::SignedOut { error: None },
        );

        let client = match previous {
            ProfileSessionState::Ready(connected) => Some(connected.client),
            ProfileSessionState::Loading | ProfileSessionState::SignedOut { .. } => None,
        };

        self.remove_profile_surfaces(&name);

        Some((name, client))
    }

    pub fn surface(&self, surface_id: &str) -> Option<&SurfaceEntry<S>> {
        self.surfaces.get(surface_id)
    }

    pub fn surface_profile(&self, surface_id: &str) -> Option<ProfileName> {
        self.surfaces
            .get(surface_id)
            .map(|entry| entry.profile.clone())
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

        if self.selected_profile.as_ref() == Some(name) {
            self.rail_hidden = false;
        }
    }

    /// Updates whether the shell's left profile rail should be hidden on compact mobile screens.
    pub fn set_rail_hidden(&mut self, surface_id: &str, hidden: bool) -> bool {
        let is_selected = self
            .surfaces
            .get(surface_id)
            .is_some_and(|entry| self.selected_profile.as_ref() == Some(&entry.profile));

        if !is_selected || self.rail_hidden == hidden {
            return false;
        }

        self.rail_hidden = hidden;
        true
    }

    pub fn rpc_target(
        &self,
        surface_id: &str,
    ) -> Result<(CanopyClient, PluginInstanceId), &'static str> {
        let surface = self
            .surfaces
            .get(surface_id)
            .ok_or("unknown plugin surface")?;

        let connected = self
            .sessions
            .get(&surface.profile)
            .and_then(ProfileSession::connected)
            .ok_or("profile is not connected")?;

        Ok((connected.client.clone(), surface.meta.instance_id))
    }

    pub fn current_user_for_surface(&self, surface_id: &str) -> Option<&UserProfileWire> {
        let surface = self.surfaces.get(surface_id)?;

        self.sessions
            .get(&surface.profile)
            .and_then(ProfileSession::connected)
            .map(|connected| &connected.current_user)
    }

    pub fn tenant_for_surface(&self, surface_id: &str) -> Option<TenantSummaryWire> {
        let surface = self.surfaces.get(surface_id)?;
        let session = self.sessions.get(&surface.profile)?;

        let slug = session
            .connected()
            .map(|connected| connected.tenant_slug.clone())
            .unwrap_or_else(|| session.profile.name.to_string());
        let name = session
            .profile
            .label
            .clone()
            .unwrap_or_else(|| slug.clone());

        Some(TenantSummaryWire { slug, name })
    }

    pub fn child_mount_client(
        &self,
        parent_surface_id: &str,
    ) -> Result<(ProfileName, CanopyClient), &'static str> {
        let parent = self
            .surfaces
            .get(parent_surface_id)
            .ok_or("parent surface no longer exists")?;

        let connected = self
            .sessions
            .get(&parent.profile)
            .and_then(ProfileSession::connected)
            .ok_or("profile is not connected")?;

        Ok((parent.profile.clone(), connected.client.clone()))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn install_root_surface(
        &mut self,
        name: &ProfileName,
        client: CanopyClient,
        tenant_slug: String,
        current_user: api_types::UserProfile,
        current_user_photo_url: Option<String>,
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

        session.state = ProfileSessionState::Ready(ConnectedProfile {
            client,
            tenant_slug,
            current_user: user_profile_to_wire(current_user),
            current_user_photo_url,
            root_meta: meta,
            root_surface_id: surface_id,
        });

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
            let mut shell = ShellState::new(ShellMode::Consent, self.theme);
            shell.fixed_server = self.fixed_server;
            shell.profiles = profiles;
            shell.selected_profile = self.selected_profile.as_ref().map(ToString::to_string);
            shell.consent_client = consent.client.clone();
            shell.consent_client_host = consent.client_host.clone();
            shell.consent_redirect_host = consent.redirect_host.clone();
            shell.consent_redirect_is_loopback = consent.redirect_is_loopback;
            shell.consent_tenant_slug = consent.tenant_slug.clone();
            shell.consent_user_display_name = consent.user_display_name.clone();
            shell.consent_user_email = consent.user_email.clone();
            shell.consent_scopes = consent.scopes.clone();
            shell.error = consent.error.clone();

            return shell;
        }

        let selected = self
            .selected_profile
            .as_ref()
            .and_then(|name| self.sessions.get(name));

        let (mode, error) = match selected {
            None => (ShellMode::Login, self.add_profile_error.clone()),
            Some(session) => {
                let mode = match session.status() {
                    ShellProfileStatus::Loading => ShellMode::Loading,
                    ShellProfileStatus::Ready => ShellMode::Ready,
                    ShellProfileStatus::SignedOut => ShellMode::Login,
                };

                (mode, session.error().map(ToOwned::to_owned))
            }
        };

        let mut shell = ShellState::new(mode, self.theme);
        shell.fixed_server = self.fixed_server;
        shell.profiles = profiles;
        shell.selected_profile = self.selected_profile.as_ref().map(ToString::to_string);
        shell.error = error;

        if let Some(connected) = selected.and_then(ProfileSession::connected) {
            shell.root_surface_id = Some(connected.root_surface_id.clone());
            shell.rail_hidden = self.rail_hidden;

            shell.current_user = Some(ShellUserSummary {
                id: connected.current_user.id.clone(),
                display_name: connected.current_user.display_name.clone(),
                email: connected.current_user.email.clone(),
                photo_url: connected.current_user_photo_url.clone(),
            });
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

/// Validates that a `Content-Type` header names a supported raster image format.
pub(crate) fn parse_allowed_raster_content_type(raw: &str) -> Option<&'static str> {
    let essence = raw
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();

    match essence.as_str() {
        "image/png" => Some("image/png"),
        "image/jpeg" => Some("image/jpeg"),
        "image/webp" => Some("image/webp"),
        "image/gif" => Some("image/gif"),
        "image/avif" => Some("image/avif"),
        _ => None,
    }
}

/// Downloads a user's raster profile photo via `client` and encodes it as a `data:` URI.
pub async fn fetch_user_photo_data_url(client: &CanopyClient, user_id: Uuid) -> Option<String> {
    let response = client.api().get_user_photo(&user_id).await.ok()?;

    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .and_then(parse_allowed_raster_content_type)?;

    if response
        .content_length()
        .is_some_and(|len| len > MAX_USER_PHOTO_BYTES as u64)
    {
        return None;
    }

    let mut stream = response.into_inner_stream();
    let mut bytes = Vec::new();

    while let Some(chunk) = stream.next().await {
        let chunk = chunk.ok()?;

        if bytes.len().saturating_add(chunk.len()) > MAX_USER_PHOTO_BYTES {
            return None;
        }

        bytes.extend_from_slice(&chunk);
    }

    if bytes.is_empty() {
        return None;
    }

    let encoded = base64::engine::general_purpose::STANDARD.encode(&bytes);

    Some(format!("data:{content_type};base64,{encoded}"))
}

/// Parses a `canopy.rpc` host call payload and invokes it on `client` for `instance_id`.
pub async fn dispatch_rpc(
    client: &CanopyClient,
    instance_id: PluginInstanceId,
    payload: &Value,
) -> Result<Value, HostCallError> {
    let (function, data) = parse_rpc_payload(payload).map_err(HostCallError::invalid_argument)?;
    let id = Uuid::from(instance_id);
    let idempotency_key = IdempotencyKey::generate().into();
    let request = api_types::RpcRequest { function, data };

    client
        .api()
        .invoke_plugin(&id, &idempotency_key, &request)
        .await
        .map_err(|err| HostCallError::from(canopy_client::ClientError::from(err)))?
        .into_inner()
        .into_result()
        .map_err(|err| HostCallError::invalid_argument(err.to_string()))
}

/// Converts an [`api_types::UserProfile`] into a plugin [`UserProfileWire`].
pub fn user_profile_to_wire(user: api_types::UserProfile) -> UserProfileWire {
    UserProfileWire {
        id: user.user_id.to_string(),
        kind: match user.kind {
            api_types::UserKind::Human => UserKindWire::Human,
            api_types::UserKind::ServiceAccount => UserKindWire::ServiceAccount,
            api_types::UserKind::Agent => UserKindWire::Agent,
        },
        role: match user.role {
            api_types::UserRole::Member => UserRoleWire::Member,
            api_types::UserRole::Admin => UserRoleWire::Admin,
            api_types::UserRole::Owner => UserRoleWire::Owner,
        },
        status: match user.status {
            api_types::UserStatus::Active => UserStatusWire::Active,
            api_types::UserStatus::Inactive => UserStatusWire::Inactive,
        },
        display_name: user.display_name,
        email: user.email,
        description: user.description,
    }
}

/// Resolves a `canopy.users.get` host call payload via [`CanopyClient::get_users`].
pub async fn dispatch_get_users(
    client: &CanopyClient,
    payload: &Value,
) -> Result<Value, HostCallError> {
    let request: GetUsersRequest = serde_json::from_value(payload.clone()).map_err(|err| {
        HostCallError::invalid_argument(format!(
            "INVALID_ARGUMENT: invalid canopy.users.get payload: {err}"
        ))
    })?;

    let ids: BTreeSet<UserId> = request
        .ids
        .into_iter()
        .map(|raw| {
            raw.parse::<UserId>().map_err(|err| {
                HostCallError::invalid_argument(format!(
                    "INVALID_ARGUMENT: invalid user id '{raw}': {err}"
                ))
            })
        })
        .collect::<Result<_, _>>()?;

    let users = client
        .get_users(&ids)
        .await
        .map_err(HostCallError::from)?
        .into_iter()
        .map(user_profile_to_wire)
        .collect();

    let response = GetUsersResponse { users };

    serde_json::to_value(response).map_err(|err| HostCallError::invalid_argument(err.to_string()))
}

/// Resolves a `canopy.users.list` host call payload via [`CanopyClient::list_users`].
pub async fn dispatch_list_users(
    client: &CanopyClient,
    instance_id: PluginInstanceId,
    payload: &Value,
) -> Result<Value, HostCallError> {
    let request: UserQueryRequest = if payload.is_null() {
        UserQueryRequest::default()
    } else {
        serde_json::from_value(payload.clone()).map_err(|err| {
            HostCallError::invalid_argument(format!(
                "INVALID_ARGUMENT: invalid canopy.users.list payload: {err}"
            ))
        })?
    };

    let (after_display_name, after_id) = match request.after {
        Some(cursor) => {
            let id = cursor.id.parse::<Uuid>().map_err(|err| {
                HostCallError::invalid_argument(format!(
                    "INVALID_ARGUMENT: invalid cursor id: {err}"
                ))
            })?;

            (Some(cursor.display_name), Some(id))
        }
        None => (None, None),
    };

    let kinds = request
        .kinds
        .unwrap_or_default()
        .into_iter()
        .map(|kind| match kind {
            UserKindWire::Human => api_types::UserKind::Human,
            UserKindWire::ServiceAccount => api_types::UserKind::ServiceAccount,
            UserKindWire::Agent => api_types::UserKind::Agent,
        })
        .collect();

    let query = InstanceUserQuery {
        query: request.query,
        kinds,
        include_inactive: request.include_inactive,
        after_display_name,
        after_id,
        limit: request.limit,
    };

    let response = client
        .list_users(instance_id, query)
        .await
        .map_err(HostCallError::from)?;

    let page = UserPageWire {
        users: response
            .users
            .into_iter()
            .map(user_profile_to_wire)
            .collect(),
        next: response.next.map(|cursor| UserCursorWire {
            display_name: cursor.display_name,
            id: cursor.id.to_string(),
        }),
    };

    serde_json::to_value(page).map_err(|err| HostCallError::invalid_argument(err.to_string()))
}

/// Builds the initial `host.params` map injected into a mounted plugin surface (`theme`, `linkState`, and `currentUser`).
/// Summary of the active tenant injected into plugin `host.params`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TenantSummaryWire {
    pub slug: String,
    pub name: String,
}

/// Builds the initial `host.params` map injected into a mounted plugin surface.
pub fn plugin_host_params(
    theme: ThemeSettings,
    link_state: HostLinkStateWire,
    current_user: &UserProfileWire,
    tenant: Option<&TenantSummaryWire>,
) -> Map<String, Value> {
    let mut params = Map::new();
    params.insert("theme".into(), theme.to_json());
    params.insert(
        "linkState".into(),
        serde_json::to_value(link_state).expect("HostLinkStateWire serializes"),
    );
    params.insert(
        "currentUser".into(),
        serde_json::to_value(current_user).expect("UserProfileWire serializes"),
    );

    if let Some(tenant) = tenant {
        params.insert(
            "tenant".into(),
            serde_json::to_value(tenant).expect("TenantSummaryWire serializes"),
        );
    }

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

/// Parses a `canopy.setRailHidden` host call payload into a boolean flag.
pub fn parse_set_rail_hidden_payload(payload: &Value) -> Result<bool, &'static str> {
    payload
        .get("hidden")
        .and_then(Value::as_bool)
        .ok_or("INVALID_ARGUMENT: canopy.setRailHidden requires a boolean hidden field")
}

fn live_sync_state_to_wire(state: LiveSyncState) -> LiveSyncStateWire {
    match state {
        LiveSyncState::Loading => LiveSyncStateWire::Loading,
        LiveSyncState::Synced => LiveSyncStateWire::Synced,
        LiveSyncState::Offline => LiveSyncStateWire::Offline,
        LiveSyncState::Error => LiveSyncStateWire::Error,
        LiveSyncState::Closed => LiveSyncStateWire::Closed,
    }
}

/// Converts a client [`LiveOpenSnapshot`] into a [`LiveOpenResponse`] wire DTO.
pub fn live_open_snapshot_to_wire(snap: LiveOpenSnapshot) -> LiveOpenResponse {
    LiveOpenResponse {
        handle_id: snap.handle_id,
        object_id: snap.object_id.to_string(),
        writable: snap.writable,
        pending_writes: snap.pending_writes,
        seq: snap.seq,
        sync_state: live_sync_state_to_wire(snap.sync_state),
        snapshot: snap.snapshot,
        presence: snap.presence,
        can_undo: snap.can_undo,
        can_redo: snap.can_redo,
    }
}

/// Converts a client [`LiveUndoRedoOutcome`] into a [`LiveUndoRedoResponse`] wire DTO.
pub fn live_undo_redo_to_wire(outcome: LiveUndoRedoOutcome) -> LiveUndoRedoResponse {
    LiveUndoRedoResponse {
        applied: outcome.applied,
        can_undo: outcome.can_undo,
        can_redo: outcome.can_redo,
    }
}

/// Encodes a [`LiveHandleEvent`] into its `(channel, payload)` pair for NSH event delivery.
pub fn encode_live_handle_event(
    handle_id: &str,
    event: LiveHandleEvent,
) -> Option<(&'static str, Value)> {
    match event {
        LiveHandleEvent::Diff {
            batch,
            created_tree_nodes,
            can_undo,
            can_redo,
        } => {
            let payload = LiveDiffEventPayload {
                handle_id: handle_id.to_owned(),
                batch,
                created_tree_nodes,
                reset_snapshot: None,
                can_undo,
                can_redo,
            };

            serde_json::to_value(payload)
                .ok()
                .map(|value| (HOST_EVENT_LIVE_DIFF, value))
        }
        LiveHandleEvent::Reset {
            snapshot,
            can_undo,
            can_redo,
            ..
        } => {
            let payload = LiveDiffEventPayload {
                handle_id: handle_id.to_owned(),
                batch: LiveDiffBatch {
                    origin: LiveDiffOrigin::Reconcile,
                    diffs: Vec::new(),
                },
                created_tree_nodes: HashMap::new(),
                reset_snapshot: Some(snapshot),
                can_undo,
                can_redo,
            };

            serde_json::to_value(payload)
                .ok()
                .map(|value| (HOST_EVENT_LIVE_DIFF, value))
        }
        LiveHandleEvent::Presence { peers } => {
            let payload = LivePresenceEventPayload {
                handle_id: handle_id.to_owned(),
                peers,
            };

            serde_json::to_value(payload)
                .ok()
                .map(|value| (HOST_EVENT_LIVE_PRESENCE, value))
        }
        LiveHandleEvent::State {
            state,
            writable,
            pending_writes,
            can_undo,
            can_redo,
            error,
        } => {
            let payload = LiveStateEventPayload {
                handle_id: handle_id.to_owned(),
                state: live_sync_state_to_wire(state),
                writable,
                pending_writes,
                can_undo,
                can_redo,
                error,
            };

            serde_json::to_value(payload)
                .ok()
                .map(|value| (HOST_EVENT_LIVE_STATE, value))
        }
    }
}

fn require_non_empty_handle_id(handle_id: String, channel: &str) -> Result<String, String> {
    if handle_id.is_empty() {
        return Err(format!(
            "INVALID_ARGUMENT: {channel} requires a non-empty handleId"
        ));
    }

    Ok(handle_id)
}

/// Parses a `canopy.live.open` host call payload into `(object_id, optional handle_id)`.
pub fn parse_live_open_payload(payload: &Value) -> Result<(LiveObjectId, Option<String>), String> {
    let request: LiveOpenRequest = serde_json::from_value(payload.clone())
        .map_err(|err| format!("INVALID_ARGUMENT: invalid canopy.live.open payload: {err}"))?;

    let object_id = request
        .object_id
        .parse::<LiveObjectId>()
        .map_err(|err| format!("INVALID_ARGUMENT: invalid objectId: {err}"))?;

    let handle_id = match request.handle_id {
        Some(id) => Some(require_non_empty_handle_id(id, "canopy.live.open")?),
        None => None,
    };

    Ok((object_id, handle_id))
}

/// Parses a `canopy.live.close` host call payload into a handle ID.
pub fn parse_live_close_payload(payload: &Value) -> Result<String, String> {
    let request: LiveCloseRequest = serde_json::from_value(payload.clone())
        .map_err(|err| format!("INVALID_ARGUMENT: invalid canopy.live.close payload: {err}"))?;

    require_non_empty_handle_id(request.handle_id, "canopy.live.close")
}

/// Parses a `canopy.live.mutate` host call payload into `(handle_id, ops, undo_group)`.
pub fn parse_live_mutate_payload(
    payload: &Value,
) -> Result<(String, Vec<LiveOp>, Option<String>), String> {
    let request: LiveMutateRequest = serde_json::from_value(payload.clone())
        .map_err(|err| format!("INVALID_ARGUMENT: invalid canopy.live.mutate payload: {err}"))?;

    let handle_id = require_non_empty_handle_id(request.handle_id, "canopy.live.mutate")?;

    Ok((handle_id, request.ops, request.undo_group))
}

/// Parses a `canopy.live.undo` or `canopy.live.redo` host call payload into a handle ID.
pub fn parse_live_undo_redo_payload(payload: &Value) -> Result<String, String> {
    let request: LiveUndoRedoRequest = serde_json::from_value(payload.clone())
        .map_err(|err| format!("INVALID_ARGUMENT: invalid canopy.live.undo/redo payload: {err}"))?;

    require_non_empty_handle_id(request.handle_id, "canopy.live.undo/redo")
}

/// Parses a `canopy.live.presence` host call payload into `(handle_id, state)`.
pub fn parse_live_presence_payload(payload: &Value) -> Result<(String, Value), String> {
    let request: LivePresenceRequest = serde_json::from_value(payload.clone())
        .map_err(|err| format!("INVALID_ARGUMENT: invalid canopy.live.presence payload: {err}"))?;

    let handle_id = require_non_empty_handle_id(request.handle_id, "canopy.live.presence")?;

    Ok((handle_id, request.state))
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

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    #[test]
    fn live_payload_parsers_reject_empty_handle_ids_and_invalid_object_ids() {
        assert!(parse_live_open_payload(&json!({ "objectId": "not-a-uuid" })).is_err());

        assert!(
            parse_live_open_payload(&json!({
                "objectId": Uuid::nil().to_string(),
                "handleId": "",
            }))
            .is_err()
        );

        let (obj, hid) = parse_live_open_payload(&json!({
            "objectId": Uuid::nil().to_string(),
            "handleId": "h-1",
        }))
        .unwrap();

        assert_eq!(obj, LiveObjectId::from(Uuid::nil()));
        assert_eq!(hid.as_deref(), Some("h-1"));

        assert!(parse_live_close_payload(&json!({ "handleId": "" })).is_err());
        assert!(parse_live_undo_redo_payload(&json!({ "handleId": "" })).is_err());
        assert!(parse_live_presence_payload(&json!({ "handleId": "", "state": null })).is_err());
        assert!(parse_live_mutate_payload(&json!({ "handleId": "", "ops": [] })).is_err());
    }

    #[test]
    fn encode_live_handle_event_encodes_reset_snapshot_as_reconcile_diff() {
        let (channel, payload) = encode_live_handle_event(
            "h-9",
            LiveHandleEvent::Reset {
                snapshot: json!({ "meta": { "title": "Rehydrated" } }),
                presence: BTreeMap::new(),
                writable: true,
                pending_writes: false,
                can_undo: false,
                can_redo: false,
            },
        )
        .unwrap();

        assert_eq!(channel, HOST_EVENT_LIVE_DIFF);
        assert_eq!(payload["handleId"], json!("h-9"));
        assert_eq!(payload["batch"]["origin"], json!("reconcile"));
        assert_eq!(
            payload["resetSnapshot"]["meta"]["title"],
            json!("Rehydrated")
        );
    }
}

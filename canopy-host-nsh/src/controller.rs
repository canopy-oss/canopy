use std::{
    future::Future,
    pin::Pin,
    sync::{Arc, Weak},
    time::Duration,
};

use canopy_client::{
    AuthorizeOptions, CanopyClient, CredentialStore, InMemoryUserCache, InMemoryUserCacheConfig,
    LoginService, OAuthClient, ProfileName, ProfileStore, RefreshingTokenProvider, ServerOrigin,
    SystemClock, TokenProvider, api_types,
};
use canopy_plugin::{host::HOST_EVENT_THEME, user::UserProfileWire};
use canopy_protocol::{PluginFilePath, PluginName};
use nsh_core::platform::Appearance;
use nsh_engine::{Bundle, HostChannel};
use parking_lot::Mutex;
use serde_json::{Map, Value, json};
use tokio::runtime::Handle;

use crate::{
    HostCore, MountedPluginMeta, PluginEventHandle, ProfileSession, ProfileSessionState,
    SHELL_CAPABILITIES, SHELL_JS, ShellState, SurfaceRegistrar, ThemeAppearanceMode, ThemeDensity,
    ThemeId, ThemeRadius, ThemeSettings, capabilities_json,
    channel::{build_plugin_bundle, configure_host_channel},
    core::{
        SESSION_EXPIRED_MESSAGE, TenantSummaryWire, derive_profile_name, fetch_plugin_source,
        fetch_user_photo_data_url, user_profile_to_wire,
    },
};

const USER_PHOTO_TIMEOUT: Duration = Duration::from_secs(5);

fn theme_appearance(settings: ThemeSettings) -> Appearance {
    match settings.appearance {
        ThemeAppearanceMode::System => Appearance::System,
        ThemeAppearanceMode::Light => Appearance::Light,
        ThemeAppearanceMode::Dark => Appearance::Dark,
    }
}

/// Pre-fetched bundle, host channel, and authenticated asset reader ready to mount in a platform `AppView`.
#[derive(Clone)]
pub struct PreparedSurface {
    pub meta: MountedPluginMeta,
    pub bundle: Bundle,
    pub host_channel: HostChannel,
    pub assets: Arc<dyn nsh_engine::Assets>,
    pub appearance: Appearance,
}

struct AuthenticatedPluginAssets {
    client: CanopyClient,
    plugin: PluginName,
    runtime: Handle,
    controller: Weak<HostController>,
    surface_id: String,
}

impl nsh_engine::Assets for AuthenticatedPluginAssets {
    fn read(&self, uri: &str) -> Result<Vec<u8>, String> {
        let raw_path = uri
            .strip_prefix("asset:/")
            .ok_or_else(|| format!("not an asset URI: {uri}"))?
            .trim_start_matches('/');

        let file_path = PluginFilePath::new(raw_path)
            .map_err(|err| format!("invalid asset path `{uri}`: {err}"))?;

        let client = self.client.clone();
        let plugin = self.plugin.clone();

        let fetch = async move { client.get_plugin_asset(&plugin, &file_path).await };

        let result = if Handle::try_current().is_ok() {
            tokio::task::block_in_place(|| self.runtime.block_on(fetch))
        } else {
            self.runtime.block_on(fetch)
        };

        match result {
            Ok(Some(bytes)) => Ok(bytes),
            Ok(None) => Err(format!("plugin asset not found: {uri}")),
            Err(err) => {
                if err.is_auth_failure()
                    && let Some(controller) = self.controller.upgrade()
                {
                    controller.handle_surface_unauthorized(&self.surface_id);
                }

                Err(err.to_string())
            }
        }
    }

    fn base(&self) -> Option<nsh_core::image::AssetBase> {
        None
    }
}

struct NativeSurface {
    prepared: PreparedSurface,
    _events: PluginEventHandle,
}

type NativeCore = HostCore<NativeSurface>;

struct ProfileSurfaceRegistrar {
    controller: Weak<HostController>,
    parent_surface_id: String,
}

impl SurfaceRegistrar for ProfileSurfaceRegistrar {
    fn mount_surface(
        &self,
        meta: MountedPluginMeta,
    ) -> Pin<Box<dyn Future<Output = Result<String, String>> + Send>> {
        let controller = self.controller.upgrade();
        let parent_surface_id = self.parent_surface_id.clone();

        Box::pin(async move {
            let Some(controller) = controller else {
                return Err("host controller shut down".to_owned());
            };

            controller
                .mount_nested_surface(&parent_surface_id, meta)
                .await
        })
    }

    fn unmount_surface(&self, surface_id: String) {
        if let Some(controller) = self.controller.upgrade() {
            controller.unmount_nested_surface(&self.parent_surface_id, &surface_id);
        }
    }

    fn set_rail_hidden(&self, hidden: bool) {
        if let Some(controller) = self.controller.upgrade() {
            controller.set_rail_hidden(&self.parent_surface_id, hidden);
        }
    }

    fn on_unauthorized(&self) {
        if let Some(controller) = self.controller.upgrade() {
            controller.handle_surface_unauthorized(&self.parent_surface_id);
        }
    }
}

/// Cross-platform native/TUI host controller backed by [`HostCore`], Tokio, and NSH [`HostChannel`].
pub struct HostController {
    runtime: tokio::runtime::Handle,
    profiles: Arc<dyn ProfileStore>,
    credentials: Arc<dyn CredentialStore>,
    oauth: Arc<dyn OAuthClient>,
    login: LoginService,
    shell_channel: HostChannel,
    core: Mutex<NativeCore>,
}

impl HostController {
    pub fn new(
        runtime: tokio::runtime::Handle,
        profiles: Arc<dyn ProfileStore>,
        credentials: Arc<dyn CredentialStore>,
        oauth: Arc<dyn OAuthClient>,
    ) -> Arc<Self> {
        let login = LoginService::new(
            Arc::clone(&profiles),
            Arc::clone(&credentials),
            Arc::clone(&oauth),
        );

        let controller = Arc::new(Self {
            runtime,
            profiles,
            credentials,
            oauth,
            login,
            shell_channel: HostChannel::new(),
            core: Mutex::new(HostCore::with_theme(false, ThemeSettings::load_local())),
        });

        controller.configure_shell_channel();
        controller.start_initial_sessions();

        controller
    }

    /// Returns the shell's NSH [`Bundle`] with [`SHELL_CAPABILITIES`] applied.
    pub fn shell_bundle(&self) -> anyhow::Result<Bundle> {
        let caps = capabilities_json(SHELL_CAPABILITIES);

        Bundle::source(SHELL_JS.to_owned())
            .with_capabilities_json(Some(&caps))
            .map_err(|err| anyhow::anyhow!("failed to build shell bundle: {err}"))
    }

    /// Returns the [`HostChannel`] bound to the shell `AppView`.
    pub fn shell_channel(&self) -> HostChannel {
        self.shell_channel.clone()
    }

    /// Returns the current [`Appearance`] for the active theme.
    pub fn appearance(&self) -> Appearance {
        theme_appearance(self.core.lock().theme)
    }

    /// Looks up a prepared plugin surface by its `surfaceId` prop.
    pub fn surface(&self, surface_id: &str) -> Option<PreparedSurface> {
        self.core
            .lock()
            .surface(surface_id)
            .map(|entry| entry.payload.prepared.clone())
    }

    fn start_initial_sessions(self: &Arc<Self>) {
        let loaded = match self.profiles.list() {
            Ok(list) => list,
            Err(error) => {
                let mut core = self.core.lock();
                core.add_profile_error = Some(error.to_string());
                self.push_shell_state(&core);
                return;
            }
        };

        if loaded.is_empty() {
            let core = self.core.lock();
            self.push_shell_state(&core);
            return;
        }

        let names = {
            let mut core = self.core.lock();
            let names = core.set_initial_profiles(loaded, None);
            self.push_shell_state(&core);
            names
        };

        for name in names {
            self.connect_profile(name);
        }
    }

    fn connect_profile(self: &Arc<Self>, name: ProfileName) {
        let server = {
            let core = self.core.lock();

            let Some(session) = core.sessions.get(&name) else {
                return;
            };

            session.profile.server.clone()
        };

        let tokens: Arc<dyn TokenProvider> = Arc::new(RefreshingTokenProvider::new(
            name.clone(),
            server.clone(),
            Arc::clone(&self.credentials),
            Arc::clone(&self.oauth),
        ));

        let controller = Arc::clone(self);

        self.runtime.spawn(async move {
            if tokens.access_token().await.is_err() {
                controller.mark_profile_signed_out(&name, None);
                return;
            }

            match CanopyClient::connect(server, tokens, |api| {
                Arc::new(InMemoryUserCache::new(
                    api,
                    InMemoryUserCacheConfig::default(),
                    Arc::new(SystemClock),
                ))
            }) {
                Ok(client) => controller.begin_bootstrap(name, client),
                Err(error) => {
                    controller.mark_profile_signed_out(&name, Some(error.to_string()));
                }
            }
        });
    }

    fn mark_profile_signed_out(&self, name: &ProfileName, error: Option<String>) {
        let mut core = self.core.lock();

        if core.mark_signed_out(name, error) {
            self.push_shell_state(&core);
        }
    }

    fn build_shell_state(&self, core: &NativeCore) -> ShellState {
        core.build_shell_state()
    }

    fn push_shell_state(&self, core: &NativeCore) {
        let shell = self.build_shell_state(core);

        if let Ok(value) = serde_json::to_value(shell) {
            let _ = self.shell_channel.send("canopy.shell.state", value);
        }
    }

    fn configure_shell_channel(self: &Arc<Self>) {
        let (theme_json, initial_shell_value) = {
            let core = self.core.lock();
            let theme = core.theme.to_json();
            let shell = serde_json::to_value(core.build_shell_state()).unwrap_or(Value::Null);
            (theme, shell)
        };

        let mut params = Map::new();
        params.insert("theme".into(), theme_json);
        params.insert("shell_state".into(), initial_shell_value);
        self.shell_channel.set_params(params);

        {
            let controller = Arc::clone(self);

            self.shell_channel
                .handle("canopy.shell.setTheme", move |call| {
                    let data = call.data();
                    let theme_id = data
                        .get("name")
                        .and_then(Value::as_str)
                        .and_then(|raw| raw.parse::<ThemeId>().ok());
                    let appearance = data
                        .get("appearance")
                        .and_then(Value::as_str)
                        .and_then(|raw| raw.parse::<ThemeAppearanceMode>().ok());
                    let density = data
                        .get("density")
                        .and_then(Value::as_str)
                        .and_then(|raw| raw.parse::<ThemeDensity>().ok());
                    let radius = data
                        .get("radius")
                        .and_then(Value::as_str)
                        .and_then(|raw| raw.parse::<ThemeRadius>().ok());
                    let font_size = data
                        .get("fontSize")
                        .and_then(Value::as_u64)
                        .and_then(|raw| u16::try_from(raw).ok());

                    if theme_id.is_some()
                        || appearance.is_some()
                        || density.is_some()
                        || radius.is_some()
                        || font_size.is_some()
                    {
                        controller.update_theme(theme_id, appearance, density, radius, font_size);
                    }

                    call.resolve(json!({ "ok": true }));
                });
        }

        {
            let controller = Arc::clone(self);

            self.shell_channel
                .handle("canopy.shell.selectProfile", move |call| {
                    if let Some(name) = call
                        .data()
                        .get("name")
                        .and_then(Value::as_str)
                        .and_then(|raw| raw.parse::<ProfileName>().ok())
                    {
                        controller.select_profile(name);
                    }

                    call.resolve(json!({ "ok": true }));
                });
        }

        {
            let controller = Arc::clone(self);

            self.shell_channel
                .handle("canopy.shell.addProfile", move |call| {
                    controller.open_add_profile();
                    call.resolve(json!({ "ok": true }));
                });
        }

        {
            let controller = Arc::clone(self);

            self.shell_channel
                .handle("canopy.shell.login", move |call| {
                    let server = call
                        .data()
                        .get("server")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(ToOwned::to_owned);

                    let tenant_slug = call
                        .data()
                        .get("tenantSlug")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(ToOwned::to_owned);

                    controller.begin_login(server, tenant_slug);
                    call.resolve(json!({ "ok": true }));
                });
        }

        {
            let controller = Arc::clone(self);

            self.shell_channel
                .handle("canopy.shell.logout", move |call| {
                    controller.begin_logout();
                    call.resolve(json!({ "ok": true }));
                });
        }
    }

    fn select_profile(&self, name: ProfileName) {
        let mut core = self.core.lock();

        if core.select_profile(name) {
            self.push_shell_state(&core);
        }
    }

    fn open_add_profile(&self) {
        let mut core = self.core.lock();
        core.begin_add_profile();
        self.push_shell_state(&core);
    }

    fn update_theme(
        &self,
        theme_id: Option<ThemeId>,
        appearance: Option<ThemeAppearanceMode>,
        density: Option<ThemeDensity>,
        radius: Option<ThemeRadius>,
        font_size: Option<u16>,
    ) {
        let (settings, theme_json, channels): (ThemeSettings, Value, Vec<HostChannel>) = {
            let mut core = self.core.lock();
            let settings = core.update_theme(theme_id, appearance, density, radius, font_size);
            let appearance = theme_appearance(settings);

            for entry in core.surfaces_mut() {
                entry.payload.prepared.appearance = appearance;
            }

            let channels = core
                .surfaces()
                .map(|entry| entry.payload.prepared.host_channel.clone())
                .collect();

            self.push_shell_state(&core);
            (settings, settings.to_json(), channels)
        };

        settings.save_local();

        let _ = self
            .shell_channel
            .send(HOST_EVENT_THEME, theme_json.clone());

        for channel in channels {
            let _ = channel.send(HOST_EVENT_THEME, theme_json.clone());
        }
    }

    fn begin_login(
        self: &Arc<Self>,
        requested_server: Option<String>,
        requested_tenant: Option<String>,
    ) {
        let target: Result<(ProfileName, ServerOrigin, Option<String>, bool), String> = {
            let mut core = self.core.lock();

            if let Some(selected_name) = core.selected_profile.clone()
                && let Some(session) = core.sessions.get_mut(&selected_name)
            {
                if let ProfileSessionState::SignedOut { error } = &mut session.state {
                    *error = None;
                }

                let server = session.profile.server.clone();
                let label = session.profile.label.clone();
                self.push_shell_state(&core);
                Ok((selected_name, server, label, false))
            } else {
                core.add_profile_error = None;
                self.push_shell_state(&core);

                let origin = requested_server
                    .ok_or_else(|| "Enter a Canopy server URL".to_owned())
                    .and_then(|raw| {
                        raw.parse::<ServerOrigin>()
                            .map_err(|err| format!("Invalid server URL: {err}"))
                    });

                let tenant = requested_tenant.ok_or_else(|| "Enter a tenant slug".to_owned());

                match (origin, tenant) {
                    (Ok(origin), Ok(tenant)) => match derive_profile_name(&origin, &tenant) {
                        Ok(name) => Ok((name, origin, Some(tenant), true)),
                        Err(err) => Err(err),
                    },
                    (Err(err), _) | (_, Err(err)) => Err(err),
                }
            }
        };

        let (name, server, label, is_new) = match target {
            Ok(target) => target,
            Err(message) => {
                let mut core = self.core.lock();
                core.add_profile_error = Some(message);
                self.push_shell_state(&core);
                return;
            }
        };

        let controller = Arc::clone(self);

        self.runtime.spawn(async move {
            let options = AuthorizeOptions {
                tenant: label.clone(),
                ..Default::default()
            };

            match controller.login.login(&name, &server, label, options).await {
                Ok(profile) => {
                    let profile_name = profile.name.clone();

                    {
                        let mut core = controller.core.lock();
                        core.upsert_loading_profile(profile);
                        controller.push_shell_state(&core);
                    }

                    controller.connect_profile(profile_name);
                }
                Err(error) => {
                    let mut core = controller.core.lock();

                    if is_new {
                        core.add_profile_error = Some(error.to_string());
                    } else if let Some(session) = core.sessions.get_mut(&name) {
                        session.state = ProfileSessionState::SignedOut {
                            error: Some(error.to_string()),
                        };
                    }

                    controller.push_shell_state(&core);
                }
            }
        });
    }

    fn begin_logout(self: &Arc<Self>) {
        let controller = Arc::clone(self);

        self.runtime.spawn(async move {
            let Some((name, client)) = ({
                let mut core = controller.core.lock();
                let target = core.take_selected_for_logout();

                if target.is_some() {
                    controller.push_shell_state(&core);
                }

                target
            }) else {
                return;
            };

            if let Some(client) = client {
                let _ = client.logout().await;
            }

            let core = controller.core.lock();

            if core.selected_profile.as_ref() == Some(&name) {
                controller.push_shell_state(&core);
            }
        });
    }

    fn begin_bootstrap(self: &Arc<Self>, name: ProfileName, client: CanopyClient) {
        let expected_tenant = {
            let mut core = self.core.lock();

            let expected = core.sessions.get_mut(&name).map(|session| {
                session.state = ProfileSessionState::Loading;

                session.profile.label.clone()
            });

            if expected.is_some() {
                self.push_shell_state(&core);
            }

            expected.flatten()
        };

        let controller = Arc::clone(self);

        self.runtime.spawn(async move {
            let (bootstrap, current_user) = match futures::try_join!(
                async {
                    client
                        .api()
                        .client_bootstrap()
                        .await
                        .map(|resp| resp.into_inner())
                        .map_err(|err| err.to_string())
                },
                async { client.current_user().await.map_err(|err| err.to_string()) },
            ) {
                Ok(pair) => pair,
                Err(error) => {
                    controller
                        .mark_profile_signed_out(&name, Some(format!("Bootstrap failed: {error}")));
                    return;
                }
            };

            if let Some(expected) = expected_tenant.as_deref()
                && !expected.eq_ignore_ascii_case(&bootstrap.tenant_info.slug)
            {
                controller.mark_profile_signed_out(
                    &name,
                    Some(format!(
                        "Signed in to tenant '{}' instead of requested tenant '{}'",
                        bootstrap.tenant_info.slug, expected
                    )),
                );

                return;
            }

            let meta = match MountedPluginMeta::try_from(bootstrap.root_plugin) {
                Ok(meta) => meta,
                Err(error) => {
                    controller.mark_profile_signed_out(
                        &name,
                        Some(format!("Invalid root plugin identity: {error}")),
                    );
                    return;
                }
            };

            let source = match fetch_plugin_source(&client, &meta.name).await {
                Ok(source) => source,
                Err(error) => {
                    let message = if error.unauthorized {
                        SESSION_EXPIRED_MESSAGE.to_owned()
                    } else {
                        format!("Failed to load root plugin: {}", error.message)
                    };

                    controller.mark_profile_signed_out(&name, Some(message));
                    return;
                }
            };

            let bundle = match build_plugin_bundle(source) {
                Ok(bundle) => bundle,
                Err(error) => {
                    controller.mark_profile_signed_out(
                        &name,
                        Some(format!("Failed to load root plugin: {error}")),
                    );
                    return;
                }
            };

            let user_id = current_user.user_id;
            let photo_client = client.clone();

            if controller
                .mount_root(
                    &name,
                    client,
                    bootstrap.tenant_info.slug,
                    current_user,
                    None,
                    meta,
                    bundle,
                )
                .is_some()
            {
                controller.fetch_and_apply_user_photo(name, photo_client, user_id);
            }
        });
    }

    fn fetch_and_apply_user_photo(
        self: &Arc<Self>,
        name: ProfileName,
        client: CanopyClient,
        user_id: uuid::Uuid,
    ) {
        let controller = Arc::clone(self);

        self.runtime.spawn(async move {
            let Ok(Some(photo_url)) = tokio::time::timeout(
                USER_PHOTO_TIMEOUT,
                fetch_user_photo_data_url(&client, user_id),
            )
            .await
            else {
                return;
            };

            let expected_user_id = user_id.to_string();
            let mut core = controller.core.lock();

            if let Some(session) = core.sessions.get_mut(&name)
                && let ProfileSessionState::Ready(connected) = &mut session.state
                && connected.current_user.id == expected_user_id
            {
                connected.current_user_photo_url = Some(photo_url);
                controller.push_shell_state(&core);
            }
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn prepare_surface(
        self: &Arc<Self>,
        surface_id: &str,
        client: &CanopyClient,
        current_user: &UserProfileWire,
        tenant: Option<&TenantSummaryWire>,
        meta: &MountedPluginMeta,
        bundle: Bundle,
        theme: ThemeSettings,
    ) -> NativeSurface {
        let host_channel = HostChannel::new();

        let registrar: Arc<dyn SurfaceRegistrar> = Arc::new(ProfileSurfaceRegistrar {
            controller: Arc::downgrade(self),
            parent_surface_id: surface_id.to_owned(),
        });

        let events = configure_host_channel(
            &host_channel,
            meta,
            theme,
            current_user,
            tenant,
            client.clone(),
            self.runtime.clone(),
            registrar,
        );

        let assets: Arc<dyn nsh_engine::Assets> = Arc::new(AuthenticatedPluginAssets {
            client: client.clone(),
            plugin: meta.name.clone(),
            runtime: self.runtime.clone(),
            controller: Arc::downgrade(self),
            surface_id: surface_id.to_owned(),
        });

        NativeSurface {
            prepared: PreparedSurface {
                meta: meta.clone(),
                bundle,
                host_channel,
                assets,
                appearance: theme_appearance(theme),
            },
            _events: events,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn mount_root(
        self: &Arc<Self>,
        name: &ProfileName,
        client: CanopyClient,
        tenant_slug: String,
        current_user: api_types::UserProfile,
        current_user_photo_url: Option<String>,
        meta: MountedPluginMeta,
        bundle: Bundle,
    ) -> Option<String> {
        let surface_id = NativeCore::next_surface_id(name, meta.instance_id);
        let mut core = self.core.lock();

        if !core.sessions.contains_key(name) {
            return None;
        }

        let theme = core.theme;
        let current_user_wire = user_profile_to_wire(current_user.clone());
        let tenant = core.sessions.get(name).map(|s| {
            let slug = s
                .connected()
                .map(|c| c.tenant_slug.clone())
                .unwrap_or_else(|| s.profile.name.to_string());
            let label = s.profile.label.clone().unwrap_or_else(|| slug.clone());

            TenantSummaryWire { slug, name: label }
        });

        let payload = self.prepare_surface(
            &surface_id,
            &client,
            &current_user_wire,
            tenant.as_ref(),
            &meta,
            bundle,
            theme,
        );

        if core.install_root_surface(
            name,
            client,
            tenant_slug,
            current_user,
            current_user_photo_url,
            meta,
            surface_id.clone(),
            payload,
        ) {
            self.push_shell_state(&core);
            Some(surface_id)
        } else {
            None
        }
    }

    async fn mount_nested_surface(
        self: &Arc<Self>,
        parent_surface_id: &str,
        meta: MountedPluginMeta,
    ) -> Result<String, String> {
        let (profile, client) = self.core.lock().child_mount_client(parent_surface_id)?;

        let source = match fetch_plugin_source(&client, &meta.name).await {
            Ok(source) => source,
            Err(err) => {
                if err.unauthorized {
                    self.handle_surface_unauthorized(parent_surface_id);
                }

                return Err(format!("Failed to load {}: {}", meta.name, err.message));
            }
        };

        let bundle = build_plugin_bundle(source)
            .map_err(|err| format!("Failed to load {}: {err}", meta.name))?;

        let surface_id = NativeCore::next_surface_id(&profile, meta.instance_id);

        let mut core = self.core.lock();
        let theme = core.theme;

        let current_user = core
            .sessions
            .get(&profile)
            .and_then(ProfileSession::connected)
            .map(|connected| connected.current_user.clone())
            .ok_or_else(|| "profile is not connected".to_owned())?;

        let tenant = core.sessions.get(&profile).map(|s| {
            let slug = s
                .connected()
                .map(|c| c.tenant_slug.clone())
                .unwrap_or_else(|| s.profile.name.to_string());
            let label = s.profile.label.clone().unwrap_or_else(|| slug.clone());

            TenantSummaryWire { slug, name: label }
        });

        let payload = self.prepare_surface(
            &surface_id,
            &client,
            &current_user,
            tenant.as_ref(),
            &meta,
            bundle,
            theme,
        );

        core.install_child_surface(
            &profile,
            parent_surface_id,
            meta,
            surface_id.clone(),
            payload,
        )?;

        Ok(surface_id)
    }

    fn unmount_nested_surface(&self, parent_surface_id: &str, target_surface_id: &str) {
        self.core
            .lock()
            .unmount_child_surface(parent_surface_id, target_surface_id);
    }

    fn set_rail_hidden(&self, surface_id: &str, hidden: bool) {
        let mut core = self.core.lock();

        if core.set_rail_hidden(surface_id, hidden) {
            self.push_shell_state(&core);
        }
    }

    fn handle_surface_unauthorized(&self, surface_id: &str) {
        let profile = self.core.lock().surface_profile(surface_id);

        if let Some(profile) = profile {
            self.mark_profile_signed_out(&profile, Some(SESSION_EXPIRED_MESSAGE.to_owned()));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use canopy_client::Profile;
    use canopy_protocol::{PluginInstanceId, PluginName};
    use nsh_core::platform::Appearance;
    use nsh_engine::Bundle;

    use super::*;
    use crate::{ShellMode, ShellProfileStatus};
    use canopy_client::{
        api::MockCanopyApi,
        services::{
            auth::MockTokenProvider,
            credentials::{CredentialStoreError, MockCredentialStore},
            events::{EventStreamError, MockEventConnector},
            oauth::MockOAuthClient,
            plugin_files::MockPluginFileClient,
            profiles::MockProfileStore,
        },
    };

    fn test_profile(name: &str, server: &str) -> Profile {
        Profile {
            name: name.parse().unwrap(),
            server: server.parse().unwrap(),
            label: None,
        }
    }

    #[tokio::test]
    async fn empty_profile_store_starts_in_registration_mode() {
        let mut profiles = MockProfileStore::new();
        profiles.expect_list().returning(|| Ok(Vec::new()));

        let controller = HostController::new(
            tokio::runtime::Handle::current(),
            Arc::new(profiles),
            Arc::new(MockCredentialStore::new()),
            Arc::new(MockOAuthClient::new()),
        );

        let shell = controller.build_shell_state(&controller.core.lock());

        assert_eq!(shell.mode, ShellMode::Login);
        assert!(shell.profiles.is_empty());
        assert!(shell.selected_profile.is_none());

        let derived =
            derive_profile_name(&"https://canopy.example.com".parse().unwrap(), "acme").unwrap();

        assert_eq!(derived.as_str(), "acme-canopy-example-com");

        let derived_port =
            derive_profile_name(&"http://localhost:3000".parse().unwrap(), "acme").unwrap();

        assert_eq!(derived_port.as_str(), "acme-localhost-3000");
    }

    #[tokio::test]
    async fn controller_manages_multiple_profiles_nested_surfaces_and_theme() {
        let work = test_profile("work", "https://work.example.com");
        let personal = test_profile("personal", "https://personal.example.com");
        let work_name = work.name.clone();
        let personal_name = personal.name.clone();

        let mut profiles = MockProfileStore::new();

        profiles.expect_list().returning({
            let work = work.clone();
            let personal = personal.clone();
            move || Ok(vec![work.clone(), personal.clone()])
        });

        let mut credentials = MockCredentialStore::new();

        credentials
            .expect_load()
            .returning(|_, _| Err(CredentialStoreError::Missing));

        let controller = HostController::new(
            tokio::runtime::Handle::current(),
            Arc::new(profiles),
            Arc::new(credentials),
            Arc::new(MockOAuthClient::new()),
        );

        tokio::task::yield_now().await;

        {
            let core = controller.core.lock();
            let shell = controller.build_shell_state(&core);

            assert_eq!(shell.profiles.len(), 2);
            assert_eq!(shell.selected_profile.as_deref(), Some("work"));
            assert_eq!(shell.mode, ShellMode::Login);
            assert_eq!(shell.profiles[0].status, ShellProfileStatus::SignedOut);
            assert_eq!(shell.profiles[1].status, ShellProfileStatus::SignedOut);
        }

        let root_id = PluginInstanceId::from(uuid::Uuid::new_v4());
        let widget_a_id = PluginInstanceId::from(uuid::Uuid::new_v4());
        let widget_b_id = PluginInstanceId::from(uuid::Uuid::new_v4());
        let nested_id = PluginInstanceId::from(uuid::Uuid::new_v4());

        let mut files = MockPluginFileClient::new();

        files.expect_get_plugin_asset().returning(|_, path| {
            if path == &PluginFilePath::frontend_script() {
                Ok(Some(b"export default () => null;".to_vec()))
            } else if path == &PluginFilePath::new("assets/logo.svg").unwrap() {
                Ok(Some(b"<svg/>".to_vec()))
            } else {
                Ok(None)
            }
        });

        let mut events = MockEventConnector::new();

        events
            .expect_connect()
            .returning(|| Err(EventStreamError::Transport(anyhow::anyhow!("offline"))));

        let client = CanopyClient::new(
            Arc::new(MockCanopyApi::new()),
            Arc::new(files),
            Some(Arc::new(MockTokenProvider::new())),
            Arc::new(events),
            Arc::new(canopy_client::services::live::MockLiveConnector::new()),
            Arc::new(canopy_client::services::users::MockUserProfileCache::new()),
        );

        let root_meta = MountedPluginMeta {
            instance_id: root_id,
            name: PluginName::try_from("@canopy/dashboard".to_owned()).unwrap(),
        };

        let current_user = api_types::UserProfile {
            user_id: uuid::Uuid::new_v4(),
            kind: api_types::UserKind::Human,
            role: api_types::UserRole::Owner,
            status: api_types::UserStatus::Active,
            display_name: "Test User".to_owned(),
            email: Some("test@example.com".to_owned()),
            description: None,
        };

        let root_key = controller
            .mount_root(
                &work_name,
                client,
                "acme-work".to_owned(),
                current_user,
                Some("data:image/png;base64,iVBORw0KGgo=".to_owned()),
                root_meta,
                Bundle::source("export default () => null;".to_owned()),
            )
            .unwrap();

        {
            let core = controller.core.lock();
            let shell = controller.build_shell_state(&core);

            assert_eq!(shell.mode, ShellMode::Ready);
            assert_eq!(shell.profiles[0].status, ShellProfileStatus::Ready);
            assert_eq!(shell.profiles[0].label, "acme-work");
            assert_eq!(shell.profiles[1].status, ShellProfileStatus::SignedOut);

            let user = shell.current_user.as_ref().unwrap();

            assert_eq!(user.display_name, "Test User");
            assert_eq!(user.email.as_deref(), Some("test@example.com"));

            assert_eq!(
                user.photo_url.as_deref(),
                Some("data:image/png;base64,iVBORw0KGgo=")
            );
        }

        // Opening add-profile clears selectedProfile and currentUser explicitly in serialized JSON.
        controller.open_add_profile();

        {
            let core = controller.core.lock();
            let shell = controller.build_shell_state(&core);
            let encoded = serde_json::to_value(&shell).unwrap();

            assert_eq!(shell.mode, ShellMode::Login);
            assert!(shell.selected_profile.is_none());
            assert!(shell.current_user.is_none());
            assert_eq!(encoded.get("selectedProfile"), Some(&Value::Null));
            assert_eq!(encoded.get("currentUser"), Some(&Value::Null));
        }

        controller.select_profile(work_name.clone());

        assert!(controller.surface(&root_key).is_some());

        // Switching to a signed-out profile shows that profile's login view without disturbing `work`.
        controller.select_profile(personal_name.clone());

        {
            let core = controller.core.lock();
            let shell = controller.build_shell_state(&core);

            assert_eq!(shell.selected_profile.as_deref(), Some("personal"));
            assert_eq!(shell.mode, ShellMode::Login);
            assert_eq!(shell.profiles[0].status, ShellProfileStatus::Ready);
        }

        controller.select_profile(work_name.clone());

        // Mount multiple sibling surfaces and a nested grandchild surface.
        let widget_a_meta = MountedPluginMeta {
            instance_id: widget_a_id,
            name: PluginName::try_from("@canopy/plugin-todo".to_owned()).unwrap(),
        };

        let widget_b_meta = MountedPluginMeta {
            instance_id: widget_b_id,
            name: PluginName::try_from("@canopy/plugin-todo".to_owned()).unwrap(),
        };

        let nested_meta = MountedPluginMeta {
            instance_id: nested_id,
            name: PluginName::try_from("@canopy/notes".to_owned()).unwrap(),
        };

        let widget_a_key = controller
            .mount_nested_surface(&root_key, widget_a_meta)
            .await
            .unwrap();

        let widget_b_key = controller
            .mount_nested_surface(&root_key, widget_b_meta)
            .await
            .unwrap();

        let nested_key = controller
            .mount_nested_surface(&widget_a_key, nested_meta)
            .await
            .unwrap();

        assert!(controller.surface(&widget_a_key).is_some());
        assert!(controller.surface(&widget_b_key).is_some());
        assert!(controller.surface(&nested_key).is_some());

        controller.update_theme(
            Some(ThemeId::Neutral),
            Some(ThemeAppearanceMode::Light),
            None,
            None,
            None,
        );

        assert_eq!(controller.appearance(), Appearance::Light);
        assert_eq!(
            controller.surface(&root_key).unwrap().appearance,
            Appearance::Light,
        );
        assert_eq!(
            controller.surface(&nested_key).unwrap().appearance,
            Appearance::Light,
        );

        // Unmounting widget A recursively tears down its nested grandchild while leaving widget B intact.
        controller.unmount_nested_surface(&root_key, &widget_a_key);

        assert!(controller.surface(&widget_a_key).is_none());
        assert!(controller.surface(&nested_key).is_none());
        assert!(controller.surface(&widget_b_key).is_some());

        let widget_b = controller.surface(&widget_b_key).unwrap();
        let assets = Arc::clone(&widget_b.assets);

        assert!(assets.base().is_none());

        let logo = tokio::task::spawn_blocking({
            let assets = Arc::clone(&assets);
            move || assets.read("asset:/assets/logo.svg")
        })
        .await
        .unwrap()
        .unwrap();

        assert_eq!(logo, b"<svg/>");
        assert!(assets.read("https://example.com/x.png").is_err());
        assert!(assets.read("asset:/../secret.txt").is_err());

        let missing = tokio::task::spawn_blocking(move || assets.read("asset:/missing.svg"))
            .await
            .unwrap();

        assert!(missing.is_err());
    }

    #[tokio::test]
    async fn authenticated_plugin_assets_signs_profile_out_on_unauthorized_asset_fetch() {
        let mut profiles = MockProfileStore::new();

        let profile = Profile {
            name: "work".parse().unwrap(),
            server: "https://work.example.com".parse().unwrap(),
            label: Some("Work".to_owned()),
        };

        profiles
            .expect_list()
            .returning(move || Ok(vec![profile.clone()]));

        let mut credentials = MockCredentialStore::new();

        credentials
            .expect_load()
            .returning(|_, _| Err(CredentialStoreError::Missing));

        let controller = HostController::new(
            tokio::runtime::Handle::current(),
            Arc::new(profiles),
            Arc::new(credentials),
            Arc::new(MockOAuthClient::new()),
        );

        tokio::task::yield_now().await;

        let mut files = MockPluginFileClient::new();

        files.expect_get_plugin_asset().once().returning(|_, _| {
            Err(
                canopy_client::services::plugin_files::PluginFileError::Unauthorized(
                    anyhow::anyhow!("expired"),
                ),
            )
        });

        let mut events = MockEventConnector::new();

        events
            .expect_connect()
            .returning(|| Err(EventStreamError::Transport(anyhow::anyhow!("offline"))));

        let client = CanopyClient::new(
            Arc::new(MockCanopyApi::new()),
            Arc::new(files),
            Some(Arc::new(MockTokenProvider::new())),
            Arc::new(events),
            Arc::new(canopy_client::services::live::MockLiveConnector::new()),
            Arc::new(canopy_client::services::users::MockUserProfileCache::new()),
        );

        let root_meta = MountedPluginMeta {
            instance_id: PluginInstanceId::from(uuid::Uuid::new_v4()),
            name: PluginName::try_from("@canopy/dashboard".to_owned()).unwrap(),
        };

        let current_user = api_types::UserProfile {
            user_id: uuid::Uuid::new_v4(),
            kind: api_types::UserKind::Human,
            role: api_types::UserRole::Owner,
            status: api_types::UserStatus::Active,
            display_name: "Alice".to_owned(),
            email: Some("alice@example.com".to_owned()),
            description: None,
        };

        let root_key = controller
            .mount_root(
                &"work".parse().unwrap(),
                client,
                "work".to_owned(),
                current_user,
                None,
                root_meta,
                build_plugin_bundle("export default () => null;".to_owned()).unwrap(),
            )
            .unwrap();

        let prepared = controller.surface(&root_key).unwrap();
        let assets = Arc::clone(&prepared.assets);

        let err = tokio::task::spawn_blocking(move || assets.read("asset:/assets/logo.svg"))
            .await
            .unwrap()
            .unwrap_err();

        assert!(err.contains("expired"));

        let core = controller.core.lock();
        let shell = controller.build_shell_state(&core);

        assert_eq!(shell.profiles[0].status, ShellProfileStatus::SignedOut);
        assert_eq!(shell.error.as_deref(), Some(SESSION_EXPIRED_MESSAGE));
    }

    #[test]
    fn allowed_raster_content_type_rejects_svg_and_data_uri_injection() {
        assert_eq!(
            crate::core::parse_allowed_raster_content_type("IMAGE/PNG; charset=binary"),
            Some("image/png")
        );

        assert_eq!(
            crate::core::parse_allowed_raster_content_type("image/webp"),
            Some("image/webp")
        );

        for rejected in [
            "image/svg+xml",
            "image/png,injected",
            "image/",
            "text/html",
            "application/octet-stream",
        ] {
            assert_eq!(
                crate::core::parse_allowed_raster_content_type(rejected),
                None
            );
        }
    }
}

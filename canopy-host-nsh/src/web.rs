use std::{cell::RefCell, collections::HashMap, rc::Rc, sync::Arc};

use canopy_client::{
    CanopyClient, InMemoryUserCache, InMemoryUserCacheConfig, LiveObjectError,
    PassthroughUserCache, Profile, ProfileName, ProfileStore, ServerOrigin, SystemClock,
    TenantBaseUrl,
    api::{AuthHook, Client as ApiClient, Error as ApiError},
    api_types,
    services::profiles::browser::BrowserProfileStore,
};
use canopy_plugin::host::{
    HOST_CALL_GET_USERS, HOST_CALL_LIST_USERS, HOST_CALL_LIVE_CLOSE, HOST_CALL_LIVE_MUTATE,
    HOST_CALL_LIVE_OPEN, HOST_CALL_LIVE_PRESENCE, HOST_CALL_LIVE_REDO, HOST_CALL_LIVE_UNDO,
    HOST_CALL_MOUNT_SURFACE, HOST_CALL_RPC, HOST_CALL_SET_RAIL_HIDDEN, HOST_CALL_UNMOUNT_SURFACE,
    HostAck, HostLinkStateWire, MountSurfaceResponse,
};
use futures::{
    StreamExt,
    future::{AbortHandle, Abortable, join_all},
};
use serde::Serialize;
use serde_json::Value;
use uuid::Uuid;
use wasm_bindgen::{JsCast, prelude::*};

use crate::{
    ConsentPrompt, HostCore, MountedPluginMeta, ProfileSessionState, ThemeAppearanceMode,
    ThemeDensity, ThemeId, ThemeRadius, ThemeSettings,
    core::{
        SESSION_EXPIRED_MESSAGE, dispatch_get_users, dispatch_list_users, dispatch_rpc,
        encode_host_bus_event, encode_live_handle_event, fetch_plugin_source,
        fetch_user_photo_data_url, live_open_snapshot_to_wire, live_undo_redo_to_wire,
        parse_live_close_payload, parse_live_mutate_payload, parse_live_open_payload,
        parse_live_presence_payload, parse_live_undo_redo_payload, parse_mount_surface_payload,
        parse_set_rail_hidden_payload, parse_unmount_surface_payload, plugin_host_params,
    },
};

const SELECTED_PROFILE_STORAGE_KEY: &str = "canopy.web.selectedProfile";

fn to_js_json<T: Serialize>(value: &T) -> Result<JsValue, JsValue> {
    let serializer = serde_wasm_bindgen::Serializer::json_compatible();

    value
        .serialize(&serializer)
        .map_err(|err| JsValue::from_str(&err.to_string()))
}

fn from_js_json(value: JsValue) -> Result<Value, JsValue> {
    if value.is_undefined() || value.is_null() {
        return Ok(Value::Null);
    }

    serde_wasm_bindgen::from_value(value).map_err(|err| JsValue::from_str(&err.to_string()))
}

fn get_callback(obj: &JsValue, name: &str) -> Result<js_sys::Function, JsValue> {
    let value = js_sys::Reflect::get(obj, &JsValue::from_str(name))?;

    value
        .dyn_into::<js_sys::Function>()
        .map_err(|_| JsValue::from_str(&format!("missing callback function '{name}'")))
}

fn browser_window() -> Result<web_sys::Window, JsValue> {
    web_sys::window().ok_or_else(|| JsValue::from_str("missing browser window"))
}

fn browser_origin() -> Result<ServerOrigin, JsValue> {
    let raw = browser_window()?
        .location()
        .origin()
        .map_err(|_| JsValue::from_str("missing window.location.origin"))?;

    raw.parse::<ServerOrigin>()
        .map_err(|err| JsValue::from_str(&err.to_string()))
}

fn load_selected_profile() -> Option<ProfileName> {
    let storage = browser_window().ok()?.local_storage().ok()??;
    let raw = storage.get_item(SELECTED_PROFILE_STORAGE_KEY).ok()??;
    raw.parse::<ProfileName>().ok()
}

fn save_selected_profile(name: Option<&ProfileName>) {
    let Some(storage) = browser_window()
        .ok()
        .and_then(|window| window.local_storage().ok().flatten())
    else {
        return;
    };

    match name {
        Some(profile) => {
            let _ = storage.set_item(SELECTED_PROFILE_STORAGE_KEY, profile.as_str());
        }
        None => {
            let _ = storage.remove_item(SELECTED_PROFILE_STORAGE_KEY);
        }
    }
}

fn url_query_param(key: &str) -> Option<String> {
    let search = browser_window().ok()?.location().search().ok()?;
    let params = web_sys::UrlSearchParams::new_with_str(&search).ok()?;
    params.get(key)
}

fn tenant_slug_from_path(pathname: &str) -> Option<String> {
    let rest = pathname.strip_prefix("/t/")?;
    let slug = rest.trim_end_matches('/');

    if slug.is_empty() || slug.contains('/') {
        return None;
    }

    Some(slug.to_ascii_lowercase())
}

fn api_error_message(err: ApiError<api_types::ErrorResponse>) -> String {
    match err {
        ApiError::ErrorResponse(response) => response.message.clone(),
        other => other.to_string(),
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct JsPreparedSurface {
    source: String,
    asset_base: String,
    params: Value,
}

struct WebHostCallbacks {
    on_shell_state: js_sys::Function,
    on_theme: js_sys::Function,
    on_surface_event: js_sys::Function,
    on_navigate: js_sys::Function,
}

impl WebHostCallbacks {
    fn from_js(obj: &JsValue) -> Result<Self, JsValue> {
        Ok(Self {
            on_shell_state: get_callback(obj, "onShellState")?,
            on_theme: get_callback(obj, "onTheme")?,
            on_surface_event: get_callback(obj, "onSurfaceEvent")?,
            on_navigate: get_callback(obj, "onNavigate")?,
        })
    }
}

struct WebSurface {
    source: String,
    asset_base: String,
    subscription: Option<AbortHandle>,
    live_generation: u64,
    live_handles: HashMap<String, (CanopyClient, AbortHandle)>,
}

impl Drop for WebSurface {
    fn drop(&mut self) {
        if let Some(handle) = self.subscription.take() {
            handle.abort();
        }

        for (handle_id, (client, abort)) in self.live_handles.drain() {
            abort.abort();
            client.live().close(&handle_id);
        }
    }
}

type WebCore = HostCore<WebSurface>;

struct WebHostInner {
    origin: ServerOrigin,
    api: ApiClient,
    profiles: BrowserProfileStore,
    core: WebCore,
    callbacks: WebHostCallbacks,
}

/// Multi-profile browser NSH host backed by [`HostCore`] and [`CanopyClient`].
#[wasm_bindgen]
pub struct WebHost {
    inner: Rc<RefCell<WebHostInner>>,
}

impl WebHost {
    fn push_shell_state(&self) {
        let (state, callback) = {
            let inner = self.inner.borrow();

            (
                inner.core.build_shell_state(),
                inner.callbacks.on_shell_state.clone(),
            )
        };

        if let Ok(value) = to_js_json(&state) {
            let _ = callback.call1(&JsValue::NULL, &value);
        }
    }

    fn emit_theme(&self, theme_json: &Value) {
        let callback = self.inner.borrow().callbacks.on_theme.clone();

        if let Ok(value) = to_js_json(theme_json) {
            let _ = callback.call1(&JsValue::NULL, &value);
        }
    }

    fn emit_navigate(&self, url: &str) {
        let callback = self.inner.borrow().callbacks.on_navigate.clone();
        let _ = callback.call1(&JsValue::NULL, &JsValue::from_str(url));
    }
}

#[wasm_bindgen]
impl WebHost {
    #[wasm_bindgen(constructor)]
    pub fn new(callbacks: JsValue) -> Result<WebHost, JsValue> {
        let origin = browser_origin()?;
        let callbacks = WebHostCallbacks::from_js(&callbacks)?;

        let api = ApiClient::new(origin.as_str(), AuthHook::default())
            .map_err(|err| JsValue::from_str(&err.to_string()))?;

        let inner = WebHostInner {
            origin,
            api,
            profiles: BrowserProfileStore::default(),
            core: HostCore::with_theme(true, ThemeSettings::load_local()),
            callbacks,
        };

        Ok(Self {
            inner: Rc::new(RefCell::new(inner)),
        })
    }

    /// Returns the initial [`ShellState`] JSON for shell bundle startup params.
    #[wasm_bindgen(js_name = initialShellState)]
    pub fn initial_shell_state(&self) -> Result<JsValue, JsValue> {
        let state = self.inner.borrow().core.build_shell_state();
        to_js_json(&state)
    }

    /// Returns the active theme preset JSON for bundle startup params.
    #[wasm_bindgen(js_name = initialTheme)]
    pub fn initial_theme(&self) -> Result<JsValue, JsValue> {
        let theme = self.inner.borrow().core.theme.to_json();
        to_js_json(&theme)
    }

    /// Returns the JSON capabilities document for the shell UI bundle.
    #[wasm_bindgen(js_name = shellCapabilities)]
    pub fn shell_capabilities() -> String {
        crate::capabilities_json(crate::SHELL_CAPABILITIES)
    }

    /// Returns the JSON capabilities document for mounted plugin bundles.
    #[wasm_bindgen(js_name = pluginCapabilities)]
    pub fn plugin_capabilities() -> String {
        crate::capabilities_json(crate::DEFAULT_PLUGIN_CAPABILITIES)
    }

    /// Looks up a prepared plugin surface (`{ source, assetBase, params }`) by its `surfaceId`.
    #[wasm_bindgen(js_name = getSurface)]
    pub fn get_surface(&self, surface_id: String) -> Result<JsValue, JsValue> {
        let inner = self.inner.borrow();

        let Some(entry) = inner.core.surface(&surface_id) else {
            return Ok(JsValue::NULL);
        };

        let Some(current_user) = inner.core.current_user_for_surface(&surface_id) else {
            return Ok(JsValue::NULL);
        };

        let tenant = inner.core.tenant_for_surface(&surface_id);
        let params = Value::Object(plugin_host_params(
            inner.core.theme,
            HostLinkStateWire::Disconnected,
            current_user,
            tenant.as_ref(),
        ));

        to_js_json(&JsPreparedSurface {
            source: entry.payload.source.clone(),
            asset_base: entry.payload.asset_base.clone(),
            params,
        })
    }

    /// Boots the browser host, resolving either `/oauth/consent` or all saved tenant profiles.
    pub async fn boot(&self) -> Result<(), JsValue> {
        let pathname = browser_window()?.location().pathname().unwrap_or_default();

        if pathname == "/oauth/consent" {
            self.boot_consent().await;
            return Ok(());
        }

        if let Some(slug) = tenant_slug_from_path(&pathname)
            && let Ok(name) = slug.parse::<ProfileName>()
        {
            let origin = self.inner.borrow().origin.clone();

            let _ = self.inner.borrow().profiles.upsert(&Profile {
                name: name.clone(),
                server: origin,
                label: Some(slug),
            });

            save_selected_profile(Some(&name));

            if let Ok(window) = browser_window()
                && let Ok(history) = window.history()
            {
                let _ = history.replace_state_with_url(&JsValue::NULL, "", Some("/"));
            }
        }

        let loaded = {
            let inner = self.inner.borrow();

            match inner.profiles.list() {
                Ok(list) => list,
                Err(err) => {
                    drop(inner);
                    self.inner.borrow_mut().core.add_profile_error = Some(err.to_string());
                    self.push_shell_state();
                    return Ok(());
                }
            }
        };

        if loaded.is_empty() {
            self.push_shell_state();
            return Ok(());
        }

        let names = self
            .inner
            .borrow_mut()
            .core
            .set_initial_profiles(loaded, load_selected_profile());

        self.push_shell_state();

        let connects = names.into_iter().map(|name| self.connect_profile(name));
        join_all(connects).await;

        Ok(())
    }

    /// Handles a `canopy.shell.*` host call from the shell UI.
    #[wasm_bindgen(js_name = handleShellCall)]
    pub async fn handle_shell_call(&self, name: String, args: JsValue) -> Result<JsValue, JsValue> {
        let payload = from_js_json(args)?;

        match name.as_str() {
            "canopy.shell.setTheme" => {
                let theme_id = payload
                    .get("name")
                    .and_then(Value::as_str)
                    .and_then(|raw| raw.parse::<ThemeId>().ok());
                let appearance = payload
                    .get("appearance")
                    .and_then(Value::as_str)
                    .and_then(|raw| raw.parse::<ThemeAppearanceMode>().ok());
                let density = payload
                    .get("density")
                    .and_then(Value::as_str)
                    .and_then(|raw| raw.parse::<ThemeDensity>().ok());
                let radius = payload
                    .get("radius")
                    .and_then(Value::as_str)
                    .and_then(|raw| raw.parse::<ThemeRadius>().ok());
                let font_size = payload
                    .get("fontSize")
                    .and_then(Value::as_u64)
                    .and_then(|raw| u16::try_from(raw).ok());

                if theme_id.is_some()
                    || appearance.is_some()
                    || density.is_some()
                    || radius.is_some()
                    || font_size.is_some()
                {
                    let settings = self
                        .inner
                        .borrow_mut()
                        .core
                        .update_theme(theme_id, appearance, density, radius, font_size);

                    settings.save_local();

                    let theme_json = settings.to_json();

                    self.emit_theme(&theme_json);
                    self.push_shell_state();
                }

                to_js_json(&HostAck { ok: true })
            }
            "canopy.shell.selectProfile" => {
                if let Some(profile_name) = payload
                    .get("name")
                    .and_then(Value::as_str)
                    .and_then(|raw| raw.parse::<ProfileName>().ok())
                {
                    if self
                        .inner
                        .borrow_mut()
                        .core
                        .select_profile(profile_name.clone())
                    {
                        save_selected_profile(Some(&profile_name));
                        self.push_shell_state();
                    }
                }

                to_js_json(&HostAck { ok: true })
            }
            "canopy.shell.addProfile" => {
                self.inner.borrow_mut().core.begin_add_profile();
                self.push_shell_state();
                to_js_json(&HostAck { ok: true })
            }
            "canopy.shell.login" => {
                self.handle_login(&payload).await?;
                to_js_json(&HostAck { ok: true })
            }
            "canopy.shell.logout" => {
                self.handle_logout().await;
                to_js_json(&HostAck { ok: true })
            }
            "canopy.shell.consent" => {
                let approved = payload
                    .get("approved")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);

                self.handle_consent(approved).await?;
                to_js_json(&HostAck { ok: true })
            }
            _ => Err(JsValue::from_str(&format!(
                "Unsupported shell call: {name}"
            ))),
        }
    }

    /// Handles a `canopy.*` host call from a mounted plugin surface.
    #[wasm_bindgen(js_name = handlePluginCall)]
    pub async fn handle_plugin_call(
        &self,
        surface_id: String,
        name: String,
        args: JsValue,
    ) -> Result<JsValue, JsValue> {
        let payload = from_js_json(args)?;

        match name.as_str() {
            HOST_CALL_RPC => {
                let (client, instance_id) = self
                    .inner
                    .borrow()
                    .core
                    .rpc_target(&surface_id)
                    .map_err(JsValue::from_str)?;

                match dispatch_rpc(&client, instance_id, &payload).await {
                    Ok(result) => to_js_json(&result),
                    Err(err) => {
                        if err.unauthorized {
                            self.handle_surface_unauthorized(&surface_id);
                        }

                        Err(JsValue::from_str(&err.message))
                    }
                }
            }
            HOST_CALL_GET_USERS => {
                let (client, _) = self
                    .inner
                    .borrow()
                    .core
                    .rpc_target(&surface_id)
                    .map_err(JsValue::from_str)?;

                match dispatch_get_users(&client, &payload).await {
                    Ok(result) => to_js_json(&result),
                    Err(err) => {
                        if err.unauthorized {
                            self.handle_surface_unauthorized(&surface_id);
                        }

                        Err(JsValue::from_str(&err.message))
                    }
                }
            }
            HOST_CALL_LIST_USERS => {
                let (client, instance_id) = self
                    .inner
                    .borrow()
                    .core
                    .rpc_target(&surface_id)
                    .map_err(JsValue::from_str)?;

                match dispatch_list_users(&client, instance_id, &payload).await {
                    Ok(result) => to_js_json(&result),
                    Err(err) => {
                        if err.unauthorized {
                            self.handle_surface_unauthorized(&surface_id);
                        }

                        Err(JsValue::from_str(&err.message))
                    }
                }
            }
            HOST_CALL_MOUNT_SURFACE => {
                let meta = parse_mount_surface_payload(&payload).map_err(JsValue::from_str)?;

                let (profile, client) = self
                    .inner
                    .borrow()
                    .core
                    .child_mount_client(&surface_id)
                    .map_err(JsValue::from_str)?;

                let source = match fetch_plugin_source(&client, &meta.name).await {
                    Ok(source) => source,
                    Err(err) => {
                        if err.unauthorized {
                            self.handle_surface_unauthorized(&surface_id);
                        }

                        return Err(JsValue::from_str(&err.message));
                    }
                };

                let child_id = WebCore::next_surface_id(&profile, meta.instance_id);

                let asset_base = client.plugin_asset_base_url(&meta.name);

                self.inner
                    .borrow_mut()
                    .core
                    .install_child_surface(
                        &profile,
                        &surface_id,
                        meta,
                        child_id.clone(),
                        WebSurface {
                            source,
                            asset_base,
                            subscription: None,
                            live_generation: 0,
                            live_handles: HashMap::new(),
                        },
                    )
                    .map_err(JsValue::from_str)?;

                to_js_json(&MountSurfaceResponse {
                    surface_id: child_id,
                })
            }
            HOST_CALL_UNMOUNT_SURFACE => {
                let target_id =
                    parse_unmount_surface_payload(&payload).map_err(JsValue::from_str)?;

                self.inner
                    .borrow_mut()
                    .core
                    .unmount_child_surface(&surface_id, &target_id);

                to_js_json(&HostAck { ok: true })
            }
            HOST_CALL_SET_RAIL_HIDDEN => {
                let hidden = parse_set_rail_hidden_payload(&payload).map_err(JsValue::from_str)?;

                let changed = self
                    .inner
                    .borrow_mut()
                    .core
                    .set_rail_hidden(&surface_id, hidden);

                if changed {
                    self.push_shell_state();
                }

                to_js_json(&HostAck { ok: true })
            }
            HOST_CALL_LIVE_OPEN => {
                let (object_id, requested_handle_id) =
                    parse_live_open_payload(&payload).map_err(|err| JsValue::from_str(&err))?;

                let (client, on_surface_event, open_generation) = {
                    let inner = self.inner.borrow();

                    let (client, _) = inner
                        .core
                        .rpc_target(&surface_id)
                        .map_err(JsValue::from_str)?;

                    let generation = inner
                        .core
                        .surface(&surface_id)
                        .map(|entry| entry.payload.live_generation)
                        .ok_or_else(|| JsValue::from_str("unknown plugin surface"))?;

                    (client, inner.callbacks.on_surface_event.clone(), generation)
                };

                let (snap, mut stream) = match client
                    .live()
                    .open_with_handle_id(object_id, requested_handle_id)
                    .await
                {
                    Ok(opened) => opened,
                    Err(err) => {
                        if matches!(err, LiveObjectError::Unauthorized) {
                            self.handle_surface_unauthorized(&surface_id);
                        }

                        return Err(JsValue::from_str(&err.to_string()));
                    }
                };

                let handle_id = snap.handle_id.clone();
                let (abort, abort_reg) = AbortHandle::new_pair();
                let target_surface = surface_id.clone();
                let pump_handle_id = handle_id.clone();

                {
                    let mut inner = self.inner.borrow_mut();

                    match inner.core.surface_mut(&surface_id) {
                        Some(entry) if entry.payload.live_generation == open_generation => {
                            entry
                                .payload
                                .live_handles
                                .insert(handle_id, (client, abort));
                        }
                        _ => {
                            abort.abort();
                            client.live().close(&handle_id);

                            return Err(JsValue::from_str(
                                "surface unmounted while opening live object",
                            ));
                        }
                    }
                }

                wasm_bindgen_futures::spawn_local(async move {
                    let pump = async move {
                        while let Some(event) = stream.next().await {
                            if let Some((channel_name, payload)) =
                                encode_live_handle_event(&pump_handle_id, event)
                                && let Ok(js_val) = to_js_json(&payload)
                            {
                                let _ = on_surface_event.call3(
                                    &JsValue::NULL,
                                    &JsValue::from_str(&target_surface),
                                    &JsValue::from_str(channel_name),
                                    &js_val,
                                );
                            }
                        }
                    };

                    let _ = Abortable::new(pump, abort_reg).await;
                });

                to_js_json(&live_open_snapshot_to_wire(snap))
            }
            HOST_CALL_LIVE_CLOSE => {
                let handle_id =
                    parse_live_close_payload(&payload).map_err(|err| JsValue::from_str(&err))?;

                let client = self
                    .inner
                    .borrow()
                    .core
                    .rpc_target(&surface_id)
                    .map(|(client, _)| client)
                    .ok();

                if let Some(entry) = self.inner.borrow_mut().core.surface_mut(&surface_id)
                    && let Some((_, abort)) = entry.payload.live_handles.remove(&handle_id)
                {
                    abort.abort();
                }

                if let Some(client) = client {
                    client.live().close(&handle_id);
                }

                to_js_json(&HostAck { ok: true })
            }
            HOST_CALL_LIVE_MUTATE => {
                let (handle_id, ops, undo_group) =
                    parse_live_mutate_payload(&payload).map_err(|err| JsValue::from_str(&err))?;

                let (client, _) = self
                    .inner
                    .borrow()
                    .core
                    .rpc_target(&surface_id)
                    .map_err(JsValue::from_str)?;

                client
                    .live()
                    .mutate(&handle_id, &ops, undo_group.as_deref())
                    .map_err(|err| JsValue::from_str(&err.to_string()))?;

                to_js_json(&HostAck { ok: true })
            }
            HOST_CALL_LIVE_UNDO => {
                let handle_id = parse_live_undo_redo_payload(&payload)
                    .map_err(|err| JsValue::from_str(&err))?;

                let (client, _) = self
                    .inner
                    .borrow()
                    .core
                    .rpc_target(&surface_id)
                    .map_err(JsValue::from_str)?;

                let outcome = client
                    .live()
                    .undo(&handle_id)
                    .map_err(|err| JsValue::from_str(&err.to_string()))?;

                to_js_json(&live_undo_redo_to_wire(outcome))
            }
            HOST_CALL_LIVE_REDO => {
                let handle_id = parse_live_undo_redo_payload(&payload)
                    .map_err(|err| JsValue::from_str(&err))?;

                let (client, _) = self
                    .inner
                    .borrow()
                    .core
                    .rpc_target(&surface_id)
                    .map_err(JsValue::from_str)?;

                let outcome = client
                    .live()
                    .redo(&handle_id)
                    .map_err(|err| JsValue::from_str(&err.to_string()))?;

                to_js_json(&live_undo_redo_to_wire(outcome))
            }
            HOST_CALL_LIVE_PRESENCE => {
                let (handle_id, state) =
                    parse_live_presence_payload(&payload).map_err(|err| JsValue::from_str(&err))?;

                let (client, _) = self
                    .inner
                    .borrow()
                    .core
                    .rpc_target(&surface_id)
                    .map_err(JsValue::from_str)?;

                client
                    .live()
                    .set_presence(&handle_id, &state)
                    .map_err(|err| JsValue::from_str(&err.to_string()))?;

                to_js_json(&HostAck { ok: true })
            }
            _ => Err(JsValue::from_str(&format!("Unsupported host call: {name}"))),
        }
    }

    /// Starts forwarding `canopy.event` and `canopy.linkState` to a newly started plugin surface.
    #[wasm_bindgen(js_name = subscribeSurface)]
    pub fn subscribe_surface(&self, surface_id: String) -> Result<(), JsValue> {
        let (client, instance_id, on_surface_event) = {
            let inner = self.inner.borrow();

            let (client, instance_id) = inner
                .core
                .rpc_target(&surface_id)
                .map_err(JsValue::from_str)?;

            (
                client,
                instance_id,
                inner.callbacks.on_surface_event.clone(),
            )
        };

        let mut subscription = client.subscribe(instance_id);
        let (abort, abort_reg) = AbortHandle::new_pair();
        let target_surface = surface_id.clone();

        wasm_bindgen_futures::spawn_local(async move {
            let pump = async move {
                while let Some(msg) = subscription.next().await {
                    if let Some((channel_name, payload)) = encode_host_bus_event(msg)
                        && let Ok(js_val) = to_js_json(&payload)
                    {
                        let _ = on_surface_event.call3(
                            &JsValue::NULL,
                            &JsValue::from_str(&target_surface),
                            &JsValue::from_str(channel_name),
                            &js_val,
                        );
                    }
                }
            };

            let _ = Abortable::new(pump, abort_reg).await;
        });

        let mut inner = self.inner.borrow_mut();

        if let Some(entry) = inner.core.surface_mut(&surface_id) {
            if let Some(prev) = entry.payload.subscription.replace(abort) {
                prev.abort();
            }
        } else {
            abort.abort();
        }

        Ok(())
    }

    /// Stops event forwarding for a surface when its DOM view is torn down.
    #[wasm_bindgen(js_name = unsubscribeSurface)]
    pub fn unsubscribe_surface(&self, surface_id: String) {
        let mut inner = self.inner.borrow_mut();

        if let Some(entry) = inner.core.surface_mut(&surface_id) {
            entry.payload.live_generation = entry.payload.live_generation.wrapping_add(1);

            if let Some(handle) = entry.payload.subscription.take() {
                handle.abort();
            }

            for (handle_id, (client, abort)) in entry.payload.live_handles.drain() {
                abort.abort();
                client.live().close(&handle_id);
            }
        }
    }
}

impl WebHost {
    async fn boot_consent(&self) {
        let Some(txn) = url_query_param("txn").and_then(|raw| raw.parse::<Uuid>().ok()) else {
            self.inner.borrow_mut().core.consent = Some(ConsentPrompt::error(
                "Missing or invalid consent transaction",
            ));
            self.push_shell_state();

            return;
        };

        let api = self.inner.borrow().api.clone();

        let info = match api.get_oauth_consent(&txn).await {
            Ok(response) => response.into_inner(),
            Err(err) if err.status().map(|status| status.as_u16()) == Some(401) => {
                self.push_shell_state();

                return;
            }
            Err(err) => {
                self.inner.borrow_mut().core.consent = Some(ConsentPrompt::error(format!(
                    "Consent error: {}",
                    api_error_message(err)
                )));
                self.push_shell_state();

                return;
            }
        };

        let client_label = if !info.client_name.is_empty() {
            info.client_name
        } else if !info.client_id.is_empty() {
            info.client_id
        } else {
            "Client".to_owned()
        };

        self.inner.borrow_mut().core.consent = Some(ConsentPrompt {
            client: Some(client_label),
            client_host: (!info.client_host.is_empty()).then_some(info.client_host),
            redirect_host: (!info.redirect_host.is_empty()).then_some(info.redirect_host),
            redirect_is_loopback: info.redirect_is_loopback,
            tenant_slug: (!info.tenant_slug.is_empty()).then_some(info.tenant_slug),
            user_display_name: (!info.user_display_name.is_empty())
                .then_some(info.user_display_name),
            user_email: (!info.user_email.is_empty()).then_some(info.user_email),
            scopes: info.scopes,
            error: None,
        });

        self.push_shell_state();
    }

    async fn connect_profile(&self, name: ProfileName) {
        let origin = self.inner.borrow().origin.clone();

        let Ok(tenant) = TenantBaseUrl::new(origin, name.as_str()) else {
            self.mark_signed_out(&name, None);
            return;
        };

        let client = match CanopyClient::connect_tenant_cookies(tenant.clone(), |api| {
            Arc::new(InMemoryUserCache::new(
                api,
                InMemoryUserCacheConfig::default(),
                Arc::new(SystemClock),
            ))
        }) {
            Ok(client) => client,
            Err(_) => {
                self.mark_signed_out(&name, None);
                return;
            }
        };

        let (bootstrap, current_user) = match futures::try_join!(
            async {
                client
                    .api()
                    .client_bootstrap()
                    .await
                    .map(|resp| resp.into_inner())
                    .map_err(|_| ())
            },
            async { client.current_user().await.map_err(|_| ()) },
        ) {
            Ok(pair) => pair,
            Err(()) => {
                self.mark_signed_out(&name, None);
                return;
            }
        };

        let meta = match MountedPluginMeta::try_from(bootstrap.root_plugin) {
            Ok(meta) => meta,
            Err(err) => {
                self.mark_signed_out(&name, Some(err));
                return;
            }
        };

        let source = match fetch_plugin_source(&client, &meta.name).await {
            Ok(source) => source,
            Err(err) => {
                let message = if err.unauthorized {
                    SESSION_EXPIRED_MESSAGE.to_owned()
                } else {
                    err.message
                };

                self.mark_signed_out(&name, Some(message));
                return;
            }
        };

        let user_id = current_user.user_id;
        let photo_client = client.clone();
        let surface_id = WebCore::next_surface_id(&name, meta.instance_id);
        let asset_base = client.plugin_asset_base_url(&meta.name);

        let installed = self.inner.borrow_mut().core.install_root_surface(
            &name,
            client,
            bootstrap.tenant_info.slug,
            current_user,
            None,
            meta,
            surface_id,
            WebSurface {
                source,
                asset_base,
                subscription: None,
                live_generation: 0,
                live_handles: HashMap::new(),
            },
        );

        if installed {
            self.push_shell_state();

            let inner = Rc::clone(&self.inner);
            let profile_name = name.clone();

            wasm_bindgen_futures::spawn_local(async move {
                let Some(photo_url) = fetch_user_photo_data_url(&photo_client, user_id).await
                else {
                    return;
                };

                let expected_user_id = user_id.to_string();

                let callback_state = {
                    let mut guard = inner.borrow_mut();

                    let updated = if let Some(session) = guard.core.sessions.get_mut(&profile_name)
                        && let ProfileSessionState::Ready(connected) = &mut session.state
                        && connected.current_user.id == expected_user_id
                    {
                        connected.current_user_photo_url = Some(photo_url);
                        true
                    } else {
                        false
                    };

                    updated.then(|| {
                        (
                            guard.core.build_shell_state(),
                            guard.callbacks.on_shell_state.clone(),
                        )
                    })
                };

                if let Some((state, callback)) = callback_state
                    && let Ok(value) = to_js_json(&state)
                {
                    let _ = callback.call1(&JsValue::NULL, &value);
                }
            });
        }
    }

    fn mark_signed_out(&self, name: &ProfileName, error: Option<String>) {
        if self.inner.borrow_mut().core.mark_signed_out(name, error) {
            self.push_shell_state();
        }
    }

    fn handle_surface_unauthorized(&self, surface_id: &str) {
        let profile = self.inner.borrow().core.surface_profile(surface_id);

        if let Some(profile) = profile {
            self.mark_signed_out(&profile, Some(SESSION_EXPIRED_MESSAGE.to_owned()));
        }
    }

    async fn handle_login(&self, payload: &Value) -> Result<(), JsValue> {
        let raw_slug = payload
            .get("tenantSlug")
            .or_else(|| payload.get("profileName"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_ascii_lowercase)
            .or_else(|| {
                self.inner
                    .borrow()
                    .core
                    .selected_profile
                    .as_ref()
                    .map(ToString::to_string)
            })
            .ok_or_else(|| JsValue::from_str("Enter a tenant slug"))?;

        let name = raw_slug
            .parse::<ProfileName>()
            .map_err(|err| JsValue::from_str(&err.to_string()))?;

        let api = self.inner.borrow().api.clone();

        let location = browser_window()?.location();
        let pathname = location.pathname().unwrap_or_default();
        let search = location.search().unwrap_or_default();

        if pathname == "/oauth/consent" {
            let txn = url_query_param("txn")
                .and_then(|raw| raw.parse::<Uuid>().ok())
                .ok_or_else(|| JsValue::from_str("Missing or invalid consent transaction"))?;

            let request = api_types::ConsentLoginRequest {
                tenant_slug: raw_slug,
                txn,
            };

            let response = api
                .login_oauth_consent(&request)
                .await
                .map_err(|err| JsValue::from_str(&api_error_message(err)))?;

            self.emit_navigate(&response.authorization_url);

            return Ok(());
        }

        let return_path = format!("{pathname}{search}");

        let response = api
            .login_tenant(Some(&return_path), &raw_slug)
            .await
            .map_err(|err| JsValue::from_str(&api_error_message(err)))?;

        {
            let mut inner = self.inner.borrow_mut();
            let origin = inner.origin.clone();

            if !inner.core.profile_order.contains(&name) {
                inner
                    .profiles
                    .upsert(&Profile {
                        name: name.clone(),
                        server: origin,
                        label: Some(raw_slug.clone()),
                    })
                    .map_err(|err| JsValue::from_str(&err.to_string()))?;

                inner.core.profile_order.push(name.clone());
            }
        }

        save_selected_profile(Some(&name));

        self.emit_navigate(&response.authorization_url);

        Ok(())
    }

    async fn handle_logout(&self) {
        let target = {
            let mut inner = self.inner.borrow_mut();
            let selected = inner.core.take_selected_for_logout();
            selected.map(|(name, client)| (name, client, inner.origin.clone()))
        };

        let Some((name, client, origin)) = target else {
            return;
        };

        self.push_shell_state();

        match client {
            Some(client) => {
                let _ = client.logout().await;
            }
            None => {
                if let Ok(tenant) = TenantBaseUrl::new(origin, name.as_str())
                    && let Ok(client) = CanopyClient::connect_tenant_cookies(tenant, |api| {
                        Arc::new(PassthroughUserCache::new(api))
                    })
                {
                    let _ = client.logout().await;
                }
            }
        }
    }

    async fn handle_consent(&self, approved: bool) -> Result<(), JsValue> {
        let txn = url_query_param("txn")
            .and_then(|raw| raw.parse::<Uuid>().ok())
            .ok_or_else(|| JsValue::from_str("Missing or invalid consent transaction"))?;

        let api = self.inner.borrow().api.clone();

        let decision = api_types::ConsentDecision { approved, txn };

        let response = api
            .submit_oauth_consent(&decision)
            .await
            .map_err(|err| JsValue::from_str(&api_error_message(err)))?;

        if let Some(redirect) = response.into_inner().redirect_url {
            self.emit_navigate(&redirect);
            return Ok(());
        }

        Err(JsValue::from_str("Consent failed"))
    }
}

use std::{
    collections::HashMap,
    num::NonZeroU16,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

use axum::{
    Json, Router,
    extract::{
        Path as AxumPath, Query as AxumQuery, State,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    http::{StatusCode, header},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
};
use canopy_host_nsh::{
    DEFAULT_PLUGIN_CAPABILITIES, ThemeAppearanceMode, ThemeId, ThemeRadius, capabilities_json,
};
use canopy_plugin::{
    host::{
        GetUsersRequest, GetUsersResponse, HOST_CALL_GET_USERS, HOST_CALL_LIST_USERS,
        HOST_CALL_LIVE_CLOSE, HOST_CALL_LIVE_MUTATE, HOST_CALL_LIVE_OPEN, HOST_CALL_LIVE_PRESENCE,
        HOST_CALL_LIVE_REDO, HOST_CALL_LIVE_UNDO, HOST_CALL_MOUNT_SURFACE, HOST_CALL_RPC,
        HOST_CALL_SET_RAIL_HIDDEN, HOST_CALL_UNMOUNT_SURFACE, HostAck, MountSurfaceRequest,
        MountSurfaceResponse, UnmountSurfaceRequest,
    },
    live::{
        LiveCloseRequest, LiveMutateRequest, LiveOpenRequest, LivePresenceRequest,
        LiveUndoRedoRequest,
    },
    user::{UserCursorWire, UserKindWire, UserPageWire, UserQueryRequest},
};
use canopy_plugin_cache::PluginFilePath;
use canopy_plugin_executor_quickjs::QuickJsPluginExecutor;
use canopy_plugin_registry::{PluginIdentity, PluginSource, oci::OciRegistryPluginSource};
use canopy_protocol::{LiveObjectId, PluginInstanceId, UserId};
use canopy_services::rpc::{
    CanopyPluginRuntime, InstanceUserCursor, InstanceUserQuery, PluginExecutor, PluginInvocation,
    UserKind,
};
use futures::StreamExt;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::AsyncReadExt;
use uuid::Uuid;

use super::runtime::{
    CapturedAgentSession, DevWsMessage, EventLogEntry, MountedSurface, RpcLogEntry,
    SandboxPluginCache, SandboxPluginRuntime, SandboxState, user_profile_to_wire,
};

const WORKBENCH_HTML: &str = include_str!("workbench.html");

/// Source of `nsh.js` and `nsh.wasm` served by `canopy plugin dev`.
#[derive(Clone)]
pub enum WebRuntimeAssets {
    Directory(PathBuf),
    #[cfg(feature = "embed-web-runtime")]
    Embedded {
        js: &'static [u8],
        wasm: Arc<Vec<u8>>,
    },
}

#[derive(Clone)]
pub struct DevServerState {
    pub sandbox: Arc<SandboxState>,
    pub cache: Arc<SandboxPluginCache>,
    pub executor: Arc<QuickJsPluginExecutor>,
    pub remote_source: Option<Arc<OciRegistryPluginSource>>,
    pub web_assets: WebRuntimeAssets,
}

pub fn router(state: DevServerState) -> Router {
    Router::new()
        .route("/", get(serve_workbench))
        .route("/nsh-web/{file}", get(serve_web_asset))
        .route(
            "/plugin-scoped-assets/{namespace}/{plugin}/{version}/{*path}",
            get(serve_scoped_plugin_asset),
        )
        .route("/plugin-assets/{*path}", get(serve_root_plugin_asset))
        .route("/__dev/ws", get(ws_handler))
        .route("/__dev/bundle", get(get_bundle))
        .route("/__dev/surface/{surface_id}", get(get_surface))
        .route("/__dev/host-call", post(handle_host_call))
        .route("/__dev/status", get(get_status))
        .route("/__dev/scenario", post(update_scenario))
        .route("/__dev/rpc", post(direct_rpc))
        .route("/__dev/state", get(get_state))
        .route("/__dev/logs", get(get_logs))
        .route("/__dev/agents", get(get_agents))
        .route("/__dev/agents/config", post(update_agent_config))
        .route("/__dev/agents/respond", post(respond_as_agent))
        .route("/__dev/errors", post(record_browser_error))
        .route("/__dev/reset", post(reset_state))
        .with_state(state)
}

async fn serve_workbench() -> Html<&'static str> {
    Html(WORKBENCH_HTML)
}

async fn serve_web_asset(
    State(state): State<DevServerState>,
    AxumPath(file): AxumPath<String>,
) -> Response {
    let (filename, content_type) = match file.as_str() {
        "nsh.js" => ("nsh.js", "application/javascript; charset=utf-8"),
        "nsh.wasm" => ("nsh.wasm", "application/wasm"),
        _ => return StatusCode::NOT_FOUND.into_response(),
    };

    let bytes = match &state.web_assets {
        WebRuntimeAssets::Directory(dir) => match tokio::fs::read(dir.join(filename)).await {
            Ok(bytes) => bytes,
            Err(_) => return StatusCode::NOT_FOUND.into_response(),
        },
        #[cfg(feature = "embed-web-runtime")]
        WebRuntimeAssets::Embedded { js, wasm } => match filename {
            "nsh.js" => js.to_vec(),
            "nsh.wasm" => (**wasm).clone(),
            _ => return StatusCode::NOT_FOUND.into_response(),
        },
    };

    (
        [
            (header::CONTENT_TYPE, content_type),
            (header::CACHE_CONTROL, "no-store"),
        ],
        bytes,
    )
        .into_response()
}

async fn serve_root_plugin_asset(
    State(state): State<DevServerState>,
    AxumPath(path): AxumPath<String>,
) -> Response {
    let identity = state.sandbox.root_instance().identity;

    serve_asset_for_identity(&state, &identity, &path)
}

async fn serve_scoped_plugin_asset(
    State(state): State<DevServerState>,
    AxumPath((namespace, plugin, version, path)): AxumPath<(String, String, String, String)>,
) -> Response {
    let Ok(name) = format!("{namespace}/{plugin}").try_into() else {
        return StatusCode::BAD_REQUEST.into_response();
    };

    let Ok(version) = version.try_into() else {
        return StatusCode::BAD_REQUEST.into_response();
    };

    let identity = PluginIdentity::new(name, version);

    serve_asset_for_identity(&state, &identity, &path)
}

fn serve_asset_for_identity(
    state: &DevServerState,
    identity: &PluginIdentity,
    path: &str,
) -> Response {
    let clean = path.trim_start_matches('/');

    let bytes = state
        .sandbox
        .assets
        .read()
        .expect("assets lock")
        .get(identity)
        .and_then(|bucket| bucket.get(clean))
        .cloned();

    let Some(bytes) = bytes else {
        return StatusCode::NOT_FOUND.into_response();
    };

    let content_type = guess_content_type(clean);

    ([(header::CONTENT_TYPE, content_type)], bytes).into_response()
}

fn guess_content_type(path: &str) -> &'static str {
    match path.rsplit('.').next().unwrap_or("") {
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "json" => "application/json",
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" => "application/javascript; charset=utf-8",
        _ => "application/octet-stream",
    }
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DevWsQuery {
    client_id: Option<String>,
}

async fn ws_handler(
    ws: WebSocketUpgrade,
    AxumQuery(query): AxumQuery<DevWsQuery>,
    State(state): State<DevServerState>,
) -> impl IntoResponse {
    let client_id = query.client_id;

    ws.on_upgrade(move |socket| handle_ws(socket, state, client_id))
}

async fn handle_ws(mut socket: WebSocket, state: DevServerState, client_id: Option<String>) {
    let mut rx = state.sandbox.ws_tx.subscribe();

    loop {
        tokio::select! {
            incoming = socket.recv() => {
                match incoming {
                    Some(Ok(Message::Close(_))) | None => break,
                    _ => {}
                }
            }
            outbound = rx.recv() => {
                match outbound {
                    Ok(msg) => {
                        let targeted = match &msg {
                            DevWsMessage::LiveDiff { client_id: target, .. }
                            | DevWsMessage::LivePresence { client_id: target, .. }
                            | DevWsMessage::LiveState { client_id: target, .. } => {
                                Some(target.as_str())
                            }
                            _ => None,
                        };

                        if let Some(target) = targeted
                            && client_id.as_deref() != Some(target)
                        {
                            continue;
                        }

                        if let Ok(text) = serde_json::to_string(&msg)
                            && socket.send(Message::Text(text.into())).await.is_err()
                        {
                            break;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                        let generation = *state.sandbox.generation.read().expect("generation lock");

                        let reload = DevWsMessage::Reload {
                            generation,
                            target: "lagged".to_owned(),
                            plugin_name: None,
                        };

                        if let Ok(text) = serde_json::to_string(&reload)
                            && socket.send(Message::Text(text.into())).await.is_err()
                        {
                            break;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        }
    }

    if let Some(cid) = client_id {
        let messages = state
            .sandbox
            .live
            .lock()
            .expect("live lock")
            .close_client(&cid);

        for msg in messages {
            let _ = state.sandbox.ws_tx.send(msg);
        }
    }
}

fn build_host_params(sandbox: &SandboxState, user_override: Option<&str>) -> Value {
    let scenario = sandbox.scenario.read().expect("scenario lock").clone();
    let current_user = user_override
        .and_then(|who| sandbox.resolve_persona(who))
        .unwrap_or_else(|| sandbox.active_persona())
        .to_wire();

    json!({
        "theme": scenario.theme_settings().to_json(),
        "linkState": scenario.link_state,
        "currentUser": current_user,
        "tenant": {
            "slug": "acme",
            "name": "Acme",
        },
    })
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UserOverrideQuery {
    user: Option<String>,
}

async fn get_bundle(
    State(state): State<DevServerState>,
    AxumQuery(query): AxumQuery<UserOverrideQuery>,
) -> Json<Value> {
    let root = state.sandbox.root_instance();
    let scenario = state
        .sandbox
        .scenario
        .read()
        .expect("scenario lock")
        .clone();
    let frontend_code = state
        .sandbox
        .frontend_for(&root.identity)
        .unwrap_or_default();
    let build_error = state
        .sandbox
        .build_error
        .read()
        .expect("build_error lock")
        .clone();
    let generation = *state.sandbox.generation.read().expect("generation lock");
    let auto_reply = *state
        .sandbox
        .agent_auto_reply
        .read()
        .expect("agent_auto_reply lock");

    let loaded_plugins: Vec<String> = state
        .sandbox
        .frontends
        .read()
        .expect("frontends lock")
        .keys()
        .map(|id| format!("{}@{}", id.name, id.version))
        .collect();

    Json(json!({
        "rootInstanceId": root.id.to_string(),
        "identity": {
            "name": root.identity.name.as_str(),
            "version": root.identity.version.as_str(),
        },
        "frontendCode": frontend_code,
        "capabilities": capabilities_json(DEFAULT_PLUGIN_CAPABILITIES),
        "params": build_host_params(&state.sandbox, query.user.as_deref()),
        "scenario": scenario,
        "personas": state.sandbox.personas,
        "buildError": build_error,
        "generation": generation,
        "agentAutoReply": auto_reply,
        "loadedPlugins": loaded_plugins,
    }))
}

async fn get_surface(
    State(state): State<DevServerState>,
    AxumPath(surface_id): AxumPath<String>,
    AxumQuery(query): AxumQuery<UserOverrideQuery>,
) -> (StatusCode, Json<Value>) {
    let surface = state
        .sandbox
        .surfaces
        .read()
        .expect("surfaces lock")
        .get(&surface_id)
        .cloned();

    let Some(surface) = surface else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "found": false, "error": "unknown surface" })),
        );
    };

    let Some(frontend_code) = state.sandbox.frontend_for(&surface.identity) else {
        return (
            StatusCode::OK,
            Json(json!({
                "found": false,
                "instanceId": surface.instance_id.to_string(),
                "identity": {
                    "name": surface.identity.name.as_str(),
                    "version": surface.identity.version.as_str(),
                },
            })),
        );
    };

    let asset_base = format!(
        "/plugin-scoped-assets/{}/{}",
        surface.identity.name.as_str(),
        surface.identity.version.as_str()
    );

    (
        StatusCode::OK,
        Json(json!({
            "found": true,
            "instanceId": surface.instance_id.to_string(),
            "identity": {
                "name": surface.identity.name.as_str(),
                "version": surface.identity.version.as_str(),
            },
            "frontendCode": frontend_code,
            "capabilities": capabilities_json(DEFAULT_PLUGIN_CAPABILITIES),
            "params": build_host_params(&state.sandbox, query.user.as_deref()),
            "assetBase": asset_base,
        })),
    )
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HostCallBody {
    instance_id: Option<String>,
    client_id: Option<String>,
    user: Option<String>,
    channel: String,
    #[serde(default)]
    args: Value,
}

async fn handle_host_call(
    State(state): State<DevServerState>,
    Json(body): Json<HostCallBody>,
) -> (StatusCode, Json<Value>) {
    let instance_id = body
        .instance_id
        .as_deref()
        .and_then(|raw| raw.parse::<PluginInstanceId>().ok())
        .unwrap_or(state.sandbox.root_instance_id);

    let client_id = body.client_id.unwrap_or_else(|| "default".to_owned());

    let actor_id = body
        .user
        .as_deref()
        .and_then(|who| state.sandbox.resolve_persona(who))
        .unwrap_or_else(|| state.sandbox.active_persona())
        .profile
        .user_id;

    let result: Result<Value, String> = match body.channel.as_str() {
        HOST_CALL_RPC => {
            let function = body
                .args
                .get("function")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned);

            let data = body.args.get("data").cloned().unwrap_or_else(|| json!([]));

            match function {
                Some(func) => {
                    invoke_sandbox_rpc(&state, instance_id, body.user.as_deref(), func, data).await
                }
                None => Err("INVALID_ARGUMENT: missing 'function' field".to_owned()),
            }
        }
        HOST_CALL_GET_USERS => handle_get_users(&state, &body.args),
        HOST_CALL_LIST_USERS => handle_list_users(&state, instance_id, &body.args).await,
        HOST_CALL_MOUNT_SURFACE => handle_mount_surface(&state, &body.args).await,
        HOST_CALL_UNMOUNT_SURFACE => {
            if let Ok(req) = serde_json::from_value::<UnmountSurfaceRequest>(body.args.clone()) {
                state
                    .sandbox
                    .surfaces
                    .write()
                    .expect("surfaces lock")
                    .remove(&req.surface_id);
            }

            Ok(serde_json::to_value(HostAck { ok: true }).expect("HostAck serializes"))
        }
        HOST_CALL_SET_RAIL_HIDDEN => {
            Ok(serde_json::to_value(HostAck { ok: true }).expect("HostAck serializes"))
        }
        HOST_CALL_LIVE_OPEN => handle_live_open(&state, client_id, actor_id, &body.args),
        HOST_CALL_LIVE_CLOSE => handle_live_close(&state, &body.args),
        HOST_CALL_LIVE_MUTATE => handle_live_mutate(&state, &body.args),
        HOST_CALL_LIVE_UNDO => handle_live_undo_redo(&state, &body.args, true),
        HOST_CALL_LIVE_REDO => handle_live_undo_redo(&state, &body.args, false),
        HOST_CALL_LIVE_PRESENCE => handle_live_presence(&state, &body.args),
        other => Err(format!("Unsupported sandbox host call: {other}")),
    };

    match result {
        Ok(data) => (StatusCode::OK, Json(json!({ "data": data }))),
        Err(error) => (StatusCode::BAD_REQUEST, Json(json!({ "error": error }))),
    }
}

fn handle_live_open(
    state: &DevServerState,
    client_id: String,
    actor_id: UserId,
    args: &Value,
) -> Result<Value, String> {
    let req: LiveOpenRequest =
        serde_json::from_value(args.clone()).map_err(|err| format!("INVALID_ARGUMENT: {err}"))?;

    let object_id: LiveObjectId = req
        .object_id
        .parse()
        .map_err(|err| format!("INVALID_ARGUMENT: invalid objectId: {err}"))?;

    let response = state.sandbox.live.lock().expect("live lock").open_handle(
        client_id,
        actor_id,
        object_id,
        req.handle_id,
    )?;

    serde_json::to_value(response).map_err(|err| err.to_string())
}

fn handle_live_close(state: &DevServerState, args: &Value) -> Result<Value, String> {
    let req: LiveCloseRequest =
        serde_json::from_value(args.clone()).map_err(|err| format!("INVALID_ARGUMENT: {err}"))?;

    let messages = state
        .sandbox
        .live
        .lock()
        .expect("live lock")
        .close_handle(&req.handle_id);

    for msg in messages {
        let _ = state.sandbox.ws_tx.send(msg);
    }

    Ok(serde_json::to_value(HostAck { ok: true }).expect("HostAck serializes"))
}

fn handle_live_mutate(state: &DevServerState, args: &Value) -> Result<Value, String> {
    let req: LiveMutateRequest =
        serde_json::from_value(args.clone()).map_err(|err| format!("INVALID_ARGUMENT: {err}"))?;

    let messages = state
        .sandbox
        .live
        .lock()
        .expect("live lock")
        .mutate_handle(&req.handle_id, &req.ops, req.undo_group.as_deref())?;

    for msg in messages {
        let _ = state.sandbox.ws_tx.send(msg);
    }

    Ok(serde_json::to_value(HostAck { ok: true }).expect("HostAck serializes"))
}

fn handle_live_undo_redo(
    state: &DevServerState,
    args: &Value,
    is_undo: bool,
) -> Result<Value, String> {
    let req: LiveUndoRedoRequest =
        serde_json::from_value(args.clone()).map_err(|err| format!("INVALID_ARGUMENT: {err}"))?;

    let (response, messages) = state
        .sandbox
        .live
        .lock()
        .expect("live lock")
        .undo_redo_handle(&req.handle_id, is_undo)?;

    for msg in messages {
        let _ = state.sandbox.ws_tx.send(msg);
    }

    serde_json::to_value(response).map_err(|err| err.to_string())
}

fn handle_live_presence(state: &DevServerState, args: &Value) -> Result<Value, String> {
    let req: LivePresenceRequest =
        serde_json::from_value(args.clone()).map_err(|err| format!("INVALID_ARGUMENT: {err}"))?;

    let messages = state
        .sandbox
        .live
        .lock()
        .expect("live lock")
        .set_presence(&req.handle_id, &req.state)?;

    for msg in messages {
        let _ = state.sandbox.ws_tx.send(msg);
    }

    Ok(serde_json::to_value(HostAck { ok: true }).expect("HostAck serializes"))
}

async fn handle_mount_surface(state: &DevServerState, args: &Value) -> Result<Value, String> {
    let req: MountSurfaceRequest =
        serde_json::from_value(args.clone()).map_err(|err| format!("INVALID_ARGUMENT: {err}"))?;

    let instance_id: PluginInstanceId = req
        .instance_id
        .parse()
        .map_err(|err| format!("INVALID_ARGUMENT: invalid instanceId: {err}"))?;

    let name = req
        .name
        .try_into()
        .map_err(|err| format!("INVALID_ARGUMENT: invalid plugin name: {err}"))?;

    let version = req
        .version
        .try_into()
        .map_err(|err| format!("INVALID_ARGUMENT: invalid plugin version: {err}"))?;

    let identity = PluginIdentity::new(name, version);

    if state.sandbox.frontend_for(&identity).is_none()
        && let Some(remote) = &state.remote_source
    {
        if let Err(err) = fetch_remote_plugin(state, remote, &identity).await {
            state.sandbox.record_error(
                "remote-plugin",
                format!("{}@{}: {err}", identity.name, identity.version),
            );
        }
    }

    let surface_id = format!("sandbox-surface-{}", Uuid::new_v4());

    state
        .sandbox
        .surfaces
        .write()
        .expect("surfaces lock")
        .insert(
            surface_id.clone(),
            MountedSurface {
                instance_id,
                identity,
            },
        );

    serde_json::to_value(MountSurfaceResponse { surface_id }).map_err(|err| err.to_string())
}

async fn fetch_remote_plugin(
    state: &DevServerState,
    source: &OciRegistryPluginSource,
    identity: &PluginIdentity,
) -> Result<(), String> {
    let mut data = source
        .fetch(identity)
        .await
        .map_err(|err| err.to_string())?;

    let frontend_path = PluginFilePath::frontend_script();
    let server_path = PluginFilePath::server_module();
    let mut frontend_code: Option<String> = None;
    let mut assets = HashMap::new();

    while let Some(entry) = data.files.next().await {
        let mut file = entry.map_err(|err| err.to_string())?;
        let mut bytes = Vec::with_capacity(file.size as usize);

        file.reader
            .read_to_end(&mut bytes)
            .await
            .map_err(|err| err.to_string())?;

        if file.path == frontend_path {
            frontend_code = Some(
                String::from_utf8(bytes).map_err(|err| format!("invalid UTF-8 frontend: {err}"))?,
            );
        } else if file.path == server_path {
            state
                .cache
                .put_file(identity.clone(), server_path.clone(), bytes);
        } else {
            assets.insert(file.path.as_path().to_string_lossy().into_owned(), bytes);
        }
    }

    let frontend = frontend_code.ok_or_else(|| "remote plugin missing frontend.js".to_owned())?;

    state
        .sandbox
        .register_plugin_assets(identity.clone(), frontend, assets);

    println!(
        "[remote-plugin] Loaded {}@{} from --plugin-source",
        identity.name, identity.version
    );

    Ok(())
}

fn handle_get_users(state: &DevServerState, args: &Value) -> Result<Value, String> {
    let request: GetUsersRequest =
        serde_json::from_value(args.clone()).map_err(|err| format!("INVALID_ARGUMENT: {err}"))?;

    let users = request
        .ids
        .iter()
        .filter_map(|id| state.sandbox.resolve_persona(id))
        .map(|persona| persona.to_wire())
        .collect();

    serde_json::to_value(GetUsersResponse { users }).map_err(|err| err.to_string())
}

async fn handle_list_users(
    state: &DevServerState,
    instance_id: PluginInstanceId,
    args: &Value,
) -> Result<Value, String> {
    let request: UserQueryRequest = if args.is_null() {
        UserQueryRequest::default()
    } else {
        serde_json::from_value(args.clone()).map_err(|err| format!("INVALID_ARGUMENT: {err}"))?
    };

    let after = match request.after {
        Some(cursor) => {
            let id = cursor
                .id
                .parse::<Uuid>()
                .map_err(|err| format!("INVALID_ARGUMENT: {err}"))?;

            Some(InstanceUserCursor {
                display_name: cursor.display_name,
                id: UserId::from(id),
            })
        }
        None => None,
    };

    let kinds = request
        .kinds
        .unwrap_or_default()
        .into_iter()
        .map(|kind| match kind {
            UserKindWire::Human => UserKind::Human,
            UserKindWire::ServiceAccount => UserKind::ServiceAccount,
            UserKindWire::Agent => UserKind::Agent,
        })
        .collect();

    let limit = request
        .limit
        .and_then(NonZeroU16::new)
        .unwrap_or(NonZeroU16::new(50).expect("non-zero"));

    let actor = state.sandbox.active_persona().profile.user_id;
    let runtime = SandboxPluginRuntime::new(
        state.sandbox.clone(),
        instance_id,
        actor,
        state.executor.clone(),
    );

    let page = runtime
        .list_users(InstanceUserQuery {
            query: request.query,
            kinds,
            include_inactive: request.include_inactive.unwrap_or(false),
            after,
            limit,
        })
        .await
        .map_err(|err| err.to_string())?;

    let wire = UserPageWire {
        users: page.users.iter().map(user_profile_to_wire).collect(),
        next: page.next.map(|cursor| UserCursorWire {
            display_name: cursor.display_name,
            id: cursor.id.to_string(),
        }),
    };

    serde_json::to_value(wire).map_err(|err| err.to_string())
}

async fn invoke_sandbox_rpc(
    state: &DevServerState,
    instance_id: PluginInstanceId,
    user_override: Option<&str>,
    function: String,
    args: Value,
) -> Result<Value, String> {
    let persona = match user_override {
        Some(who) => state
            .sandbox
            .resolve_persona(who)
            .ok_or_else(|| format!("unknown sandbox user '{who}'"))?,
        None => state.sandbox.active_persona(),
    };

    let instance = state
        .sandbox
        .instances
        .read()
        .expect("instances lock")
        .get(&instance_id)
        .cloned()
        .ok_or_else(|| format!("plugin instance {instance_id} not found"))?;

    let sessions_before = state
        .sandbox
        .agent_sessions
        .read()
        .expect("agent sessions lock")
        .len();

    let serialized_args = serde_json::to_string(&args).map_err(|err| err.to_string())?;

    let runtime: Arc<dyn CanopyPluginRuntime> = Arc::new(SandboxPluginRuntime::new(
        state.sandbox.clone(),
        instance_id,
        persona.profile.user_id,
        state.executor.clone(),
    ));

    let invocation = PluginInvocation {
        tenant_id: state.sandbox.tenant_id,
        user_id: persona.profile.user_id,
        instance,
        function: function.clone(),
        args: serialized_args,
    };

    let started = Instant::now();
    let outcome = state.executor.invoke(invocation, runtime).await;
    let duration_ms = started.elapsed().as_millis() as u64;

    match outcome {
        Ok(output) => {
            state.sandbox.record_rpc(RpcLogEntry {
                timestamp: chrono::Utc::now(),
                user: persona.handle.clone(),
                instance_id: instance_id.to_string(),
                function,
                args,
                ok: true,
                duration_ms,
                error: None,
            });

            for event in output.events.value {
                state.sandbox.record_event(EventLogEntry {
                    timestamp: chrono::Utc::now(),
                    instance_id: instance_id.to_string(),
                    name: event.name,
                    payload: event.payload,
                });
            }

            let auto_reply = *state
                .sandbox
                .agent_auto_reply
                .read()
                .expect("agent_auto_reply lock");

            if auto_reply {
                let new_sessions: Vec<CapturedAgentSession> = state
                    .sandbox
                    .agent_sessions
                    .read()
                    .expect("agent sessions lock")
                    .iter()
                    .skip(sessions_before)
                    .cloned()
                    .collect();

                for session in new_sessions {
                    spawn_mock_agent_auto_reply(state.clone(), session);
                }
            }

            Ok(output.data.value)
        }
        Err(err) => {
            let message = err.to_string();

            state.sandbox.record_rpc(RpcLogEntry {
                timestamp: chrono::Utc::now(),
                user: persona.handle.clone(),
                instance_id: instance_id.to_string(),
                function,
                args,
                ok: false,
                duration_ms,
                error: Some(message.clone()),
            });

            state.sandbox.record_error("rpc", &message);

            Err(message)
        }
    }
}

fn spawn_mock_agent_auto_reply(state: DevServerState, session: CapturedAgentSession) {
    tokio::spawn(async move {
        let Ok(instance_id) = session.instance_id.parse::<PluginInstanceId>() else {
            return;
        };

        let thread_id = session
            .context
            .as_ref()
            .and_then(|ctx| ctx.get("thread_id").or_else(|| ctx.get("threadId")))
            .and_then(Value::as_str)
            .map(ToOwned::to_owned);

        let Some(thread_id) = thread_id else {
            return;
        };

        let _ = invoke_sandbox_rpc(
            &state,
            instance_id,
            Some(&session.agent_id),
            "update_agent_status".to_owned(),
            json!([thread_id, "Working on your request (simulated agent)..."]),
        )
        .await;

        tokio::time::sleep(Duration::from_millis(600)).await;

        let summary = format!(
            "Simulated reply from **@{}**: received your prompt ({} chars).",
            session.agent_handle,
            session.prompt.len()
        );

        let _ = invoke_sandbox_rpc(
            &state,
            instance_id,
            Some(&session.agent_id),
            "reply".to_owned(),
            json!([thread_id, summary]),
        )
        .await;
    });
}

async fn get_status(State(state): State<DevServerState>) -> Json<Value> {
    let root = state.sandbox.root_instance();
    let scenario = state
        .sandbox
        .scenario
        .read()
        .expect("scenario lock")
        .clone();
    let build_error = state
        .sandbox
        .build_error
        .read()
        .expect("build_error lock")
        .clone();
    let generation = *state.sandbox.generation.read().expect("generation lock");
    let last_built_at = *state
        .sandbox
        .last_built_at
        .read()
        .expect("last_built_at lock");
    let error_count = state
        .sandbox
        .error_logs
        .read()
        .expect("error_logs lock")
        .len();
    let rpc_count = state.sandbox.rpc_logs.read().expect("rpc_logs lock").len();
    let agent_session_count = state
        .sandbox
        .agent_sessions
        .read()
        .expect("agent sessions lock")
        .len();

    let loaded_plugins: Vec<String> = state
        .sandbox
        .frontends
        .read()
        .expect("frontends lock")
        .keys()
        .map(|id| format!("{}@{}", id.name, id.version))
        .collect();

    Json(json!({
        "ok": build_error.is_none(),
        "identity": {
            "name": root.identity.name.as_str(),
            "version": root.identity.version.as_str(),
        },
        "rootInstanceId": root.id.to_string(),
        "loadedPlugins": loaded_plugins,
        "generation": generation,
        "lastBuiltAt": last_built_at,
        "buildError": build_error,
        "scenario": scenario,
        "counts": {
            "rpcs": rpc_count,
            "errors": error_count,
            "agentSessions": agent_session_count,
        },
    }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ScenarioPatch {
    user: Option<String>,
    theme: Option<ThemeId>,
    appearance: Option<ThemeAppearanceMode>,
    radius: Option<ThemeRadius>,
    link_state: Option<String>,
}

async fn update_scenario(
    State(state): State<DevServerState>,
    Json(patch): Json<ScenarioPatch>,
) -> (StatusCode, Json<Value>) {
    let mut user_changed = false;
    let mut theme_changed = false;
    let mut link_changed = false;

    if let Some(ref user) = patch.user
        && state.sandbox.resolve_persona(user).is_none()
    {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": format!("unknown user '{user}'") })),
        );
    }

    let updated = {
        let mut scenario = state.sandbox.scenario.write().expect("scenario lock");

        if let Some(user) = patch.user
            && let Some(persona) = state.sandbox.resolve_persona(&user)
            && scenario.user != persona.handle
        {
            scenario.user = persona.handle.clone();
            user_changed = true;
        }

        if let Some(theme) = patch.theme
            && scenario.theme != theme
        {
            scenario.theme = theme;
            theme_changed = true;
        }

        if let Some(appearance) = patch.appearance
            && scenario.appearance != appearance
        {
            scenario.appearance = appearance;
            theme_changed = true;
        }

        if let Some(radius) = patch.radius
            && scenario.radius != radius
        {
            scenario.radius = radius;
            theme_changed = true;
        }

        if let Some(link_state) = patch.link_state
            && matches!(link_state.as_str(), "connected" | "disconnected")
            && scenario.link_state != link_state
        {
            scenario.link_state = link_state;
            link_changed = true;
        }

        scenario.clone()
    };

    let current_user = state.sandbox.active_persona().to_wire();

    let _ = state.sandbox.ws_tx.send(DevWsMessage::Scenario {
        scenario: updated.clone(),
        current_user: current_user.clone(),
    });

    if theme_changed {
        let _ = state.sandbox.ws_tx.send(DevWsMessage::Theme {
            theme: updated.theme_settings().to_json(),
        });
    }

    if link_changed {
        let _ = state.sandbox.ws_tx.send(DevWsMessage::LinkState {
            state: updated.link_state.clone(),
        });
    }

    if user_changed {
        let next_gen = {
            let mut generation = state.sandbox.generation.write().expect("generation lock");
            *generation += 1;
            *generation
        };

        let _ = state.sandbox.ws_tx.send(DevWsMessage::Reload {
            generation: next_gen,
            target: "user".to_owned(),
            plugin_name: None,
        });
    }

    (
        StatusCode::OK,
        Json(json!({
            "scenario": updated,
            "currentUser": current_user,
        })),
    )
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DirectRpcBody {
    user: Option<String>,
    instance_id: Option<String>,
    function: String,
    #[serde(default)]
    args: Value,
}

async fn direct_rpc(
    State(state): State<DevServerState>,
    Json(body): Json<DirectRpcBody>,
) -> (StatusCode, Json<Value>) {
    let instance_id = body
        .instance_id
        .as_deref()
        .and_then(|raw| raw.parse::<PluginInstanceId>().ok())
        .unwrap_or(state.sandbox.root_instance_id);

    let args = if body.args.is_null() {
        json!([])
    } else {
        body.args
    };

    match invoke_sandbox_rpc(
        &state,
        instance_id,
        body.user.as_deref(),
        body.function,
        args,
    )
    .await
    {
        Ok(data) => (StatusCode::OK, Json(json!({ "ok": true, "data": data }))),
        Err(error) => (
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "error": error })),
        ),
    }
}

async fn get_agents(State(state): State<DevServerState>) -> Json<Value> {
    let auto_reply = *state
        .sandbox
        .agent_auto_reply
        .read()
        .expect("agent_auto_reply lock");

    let sessions: Vec<_> = state
        .sandbox
        .agent_sessions
        .read()
        .expect("agent sessions lock")
        .iter()
        .cloned()
        .collect();

    Json(json!({
        "autoReply": auto_reply,
        "sessions": sessions,
    }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AgentConfigBody {
    auto_reply: bool,
}

async fn update_agent_config(
    State(state): State<DevServerState>,
    Json(body): Json<AgentConfigBody>,
) -> Json<Value> {
    *state
        .sandbox
        .agent_auto_reply
        .write()
        .expect("agent_auto_reply lock") = body.auto_reply;

    Json(json!({ "autoReply": body.auto_reply }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AgentRespondBody {
    session_id: Option<String>,
    instance_id: Option<String>,
    agent_id: Option<String>,
    function: String,
    #[serde(default)]
    args: Value,
}

async fn respond_as_agent(
    State(state): State<DevServerState>,
    Json(body): Json<AgentRespondBody>,
) -> (StatusCode, Json<Value>) {
    let session = body.session_id.as_deref().and_then(|sid| {
        state
            .sandbox
            .agent_sessions
            .read()
            .expect("agent sessions lock")
            .iter()
            .find(|s| s.session_id == sid)
            .cloned()
    });

    let instance_id = body
        .instance_id
        .as_deref()
        .or_else(|| session.as_ref().map(|s| s.instance_id.as_str()))
        .and_then(|raw| raw.parse::<PluginInstanceId>().ok())
        .unwrap_or(state.sandbox.root_instance_id);

    let agent = body
        .agent_id
        .or_else(|| session.map(|s| s.agent_id))
        .unwrap_or_else(|| "coder".to_owned());

    let args = if body.args.is_null() {
        json!([])
    } else {
        body.args
    };

    match invoke_sandbox_rpc(&state, instance_id, Some(&agent), body.function, args).await {
        Ok(data) => (StatusCode::OK, Json(json!({ "ok": true, "data": data }))),
        Err(error) => (
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "error": error })),
        ),
    }
}

async fn get_state(State(state): State<DevServerState>) -> Json<Value> {
    let instances: Vec<_> = state
        .sandbox
        .instances
        .read()
        .expect("instances lock")
        .values()
        .cloned()
        .collect();

    let objects: serde_json::Map<String, Value> = state
        .sandbox
        .objects
        .read()
        .expect("objects lock")
        .iter()
        .map(|(instance_id, bucket)| {
            let list: Vec<_> = bucket.values().cloned().collect();

            (
                instance_id.to_string(),
                serde_json::to_value(list).unwrap_or(Value::Null),
            )
        })
        .collect();

    let agents: Vec<_> = state
        .sandbox
        .agent_sessions
        .read()
        .expect("agent sessions lock")
        .iter()
        .cloned()
        .collect();

    let live_objects = state
        .sandbox
        .live
        .lock()
        .expect("live lock")
        .debug_snapshot();

    Json(json!({
        "rootInstanceId": state.sandbox.root_instance_id.to_string(),
        "personas": state.sandbox.personas,
        "instances": instances,
        "objects": objects,
        "liveObjects": live_objects,
        "agentSessions": agents,
    }))
}

async fn get_logs(State(state): State<DevServerState>) -> Json<Value> {
    let rpcs: Vec<_> = state
        .sandbox
        .rpc_logs
        .read()
        .expect("rpc logs lock")
        .iter()
        .cloned()
        .collect();

    let events: Vec<_> = state
        .sandbox
        .event_logs
        .read()
        .expect("event logs lock")
        .iter()
        .cloned()
        .collect();

    let errors: Vec<_> = state
        .sandbox
        .error_logs
        .read()
        .expect("error logs lock")
        .iter()
        .cloned()
        .collect();

    Json(json!({
        "rpcs": rpcs,
        "events": events,
        "errors": errors,
    }))
}

#[derive(Deserialize)]
struct BrowserErrorBody {
    source: String,
    message: String,
}

async fn record_browser_error(
    State(state): State<DevServerState>,
    Json(body): Json<BrowserErrorBody>,
) -> Json<Value> {
    state.sandbox.record_error(body.source, body.message);

    Json(json!({ "ok": true }))
}

async fn reset_state(State(state): State<DevServerState>) -> Json<Value> {
    state.sandbox.reset();

    Json(json!({ "ok": true }))
}

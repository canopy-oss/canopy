use std::{future::Future, pin::Pin, sync::Arc};

use canopy_client::CanopyClient;
use canopy_plugin::{
    host::{
        HOST_CALL_GET_USERS, HOST_CALL_LIST_USERS, HOST_CALL_MOUNT_SURFACE, HOST_CALL_RPC,
        HOST_CALL_SET_RAIL_HIDDEN, HOST_CALL_UNMOUNT_SURFACE, HostAck, HostLinkStateWire,
        MountSurfaceResponse,
    },
    user::UserProfileWire,
};
use futures::StreamExt;
use nsh_engine::{Bundle, HostChannel};

use crate::{
    DEFAULT_PLUGIN_CAPABILITIES, MountedPluginMeta, ThemeSettings, capabilities_json,
    core::{
        TenantSummaryWire, dispatch_get_users, dispatch_list_users, dispatch_rpc,
        encode_host_bus_event, parse_mount_surface_payload, parse_set_rail_hidden_payload,
        parse_unmount_surface_payload, plugin_host_params,
    },
};

/// Active event-bus subscription handle for a mounted plugin surface.
pub struct PluginEventHandle {
    task: tokio::task::JoinHandle<()>,
}

impl Drop for PluginEventHandle {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Host callback interface allowing a mounted plugin surface to mount or unmount nested child surfaces within its own profile.
pub trait SurfaceRegistrar: Send + Sync + 'static {
    fn mount_surface(
        &self,
        meta: MountedPluginMeta,
    ) -> Pin<Box<dyn Future<Output = Result<String, String>> + Send>>;

    fn unmount_surface(&self, surface_id: String);

    fn set_rail_hidden(&self, _hidden: bool) {}

    fn on_unauthorized(&self) {}
}

/// Compiles a plugin's UTF-8 `frontend.js` source into an NSH [`Bundle`] with [`DEFAULT_PLUGIN_CAPABILITIES`].
pub fn build_plugin_bundle(source: String) -> anyhow::Result<Bundle> {
    let caps = capabilities_json(DEFAULT_PLUGIN_CAPABILITIES);

    Bundle::source(source)
        .with_capabilities_json(Some(&caps))
        .map_err(|err| anyhow::anyhow!("failed to configure plugin bundle: {err}"))
}

/// Mounts Canopy host params, RPC routing, user directory, nested surface mounting, and live event forwarding onto an NSH [`HostChannel`].
pub fn configure_host_channel(
    channel: &HostChannel,
    meta: &MountedPluginMeta,
    theme: ThemeSettings,
    current_user: &UserProfileWire,
    tenant: Option<&TenantSummaryWire>,
    client: CanopyClient,
    runtime: tokio::runtime::Handle,
    registrar: Arc<dyn SurfaceRegistrar>,
) -> PluginEventHandle {
    let initial_params = plugin_host_params(
        theme,
        HostLinkStateWire::Disconnected,
        current_user,
        tenant,
    );

    channel.set_params(initial_params.clone());

    {
        let instance_id = meta.instance_id;
        let rpc_client = client.clone();
        let registrar = Arc::clone(&registrar);
        let runtime = runtime.clone();

        channel.handle(HOST_CALL_RPC, move |call| {
            let payload = call.data().clone();
            let rpc_client = rpc_client.clone();
            let registrar = Arc::clone(&registrar);

            runtime.spawn(async move {
                match dispatch_rpc(&rpc_client, instance_id, &payload).await {
                    Ok(value) => call.resolve(value),
                    Err(err) => {
                        if err.unauthorized {
                            registrar.on_unauthorized();
                        }

                        call.reject(err.message);
                    }
                }
            });
        });
    }

    {
        let registrar = Arc::clone(&registrar);
        let runtime = runtime.clone();

        channel.handle(HOST_CALL_MOUNT_SURFACE, move |call| {
            let meta = match parse_mount_surface_payload(call.data()) {
                Ok(parsed) => parsed,
                Err(message) => {
                    call.reject(message);
                    return;
                }
            };

            let future = registrar.mount_surface(meta);

            runtime.spawn(async move {
                match future.await {
                    Ok(surface_id) => {
                        let response = MountSurfaceResponse { surface_id };

                        call.resolve(
                            serde_json::to_value(response)
                                .expect("MountSurfaceResponse serializes"),
                        );
                    }
                    Err(err) => call.reject(err),
                }
            });
        });
    }

    {
        let registrar = Arc::clone(&registrar);

        channel.handle(HOST_CALL_UNMOUNT_SURFACE, move |call| {
            let surface_id = match parse_unmount_surface_payload(call.data()) {
                Ok(id) => id,
                Err(message) => {
                    call.reject(message);
                    return;
                }
            };

            registrar.unmount_surface(surface_id);
            call.resolve(serde_json::to_value(HostAck { ok: true }).expect("HostAck serializes"));
        });
    }

    {
        let registrar = Arc::clone(&registrar);

        channel.handle(HOST_CALL_SET_RAIL_HIDDEN, move |call| {
            let hidden = match parse_set_rail_hidden_payload(call.data()) {
                Ok(hidden) => hidden,
                Err(message) => {
                    call.reject(message);
                    return;
                }
            };

            registrar.set_rail_hidden(hidden);
            call.resolve(serde_json::to_value(HostAck { ok: true }).expect("HostAck serializes"));
        });
    }

    {
        let users_client = client.clone();
        let registrar = Arc::clone(&registrar);
        let runtime = runtime.clone();

        channel.handle(HOST_CALL_GET_USERS, move |call| {
            let payload = call.data().clone();
            let users_client = users_client.clone();
            let registrar = Arc::clone(&registrar);

            runtime.spawn(async move {
                match dispatch_get_users(&users_client, &payload).await {
                    Ok(value) => call.resolve(value),
                    Err(err) => {
                        if err.unauthorized {
                            registrar.on_unauthorized();
                        }

                        call.reject(err.message);
                    }
                }
            });
        });
    }

    {
        let instance_id = meta.instance_id;
        let users_client = client.clone();
        let registrar = Arc::clone(&registrar);
        let runtime = runtime.clone();

        channel.handle(HOST_CALL_LIST_USERS, move |call| {
            let payload = call.data().clone();
            let users_client = users_client.clone();
            let registrar = Arc::clone(&registrar);

            runtime.spawn(async move {
                match dispatch_list_users(&users_client, instance_id, &payload).await {
                    Ok(value) => call.resolve(value),
                    Err(err) => {
                        if err.unauthorized {
                            registrar.on_unauthorized();
                        }

                        call.reject(err.message);
                    }
                }
            });
        });
    }

    let mut subscription = client.subscribe(meta.instance_id);
    let channel_clone = channel.clone();
    let mut params = initial_params;

    let task = runtime.spawn(async move {
        while let Some(event) = subscription.next().await {
            if let Some((channel_name, payload)) = encode_host_bus_event(event) {
                if channel_name == canopy_plugin::host::HOST_EVENT_LINK_STATE
                    && let Some(state) = payload.get("state").cloned()
                {
                    params.insert("linkState".into(), state);
                    channel_clone.set_params(params.clone());
                }

                let _ = channel_clone.send(channel_name, payload);
            }
        }
    });

    PluginEventHandle { task }
}

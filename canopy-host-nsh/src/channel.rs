use std::{future::Future, pin::Pin, sync::Arc};

use canopy_client::CanopyClient;
use canopy_plugin::host::{
    HOST_CALL_MOUNT_SURFACE, HOST_CALL_RPC, HOST_CALL_UNMOUNT_SURFACE, HostAck, HostLinkStateWire,
    MountSurfaceResponse,
};
use futures::StreamExt;
use nsh_engine::{Bundle, HostChannel};

use crate::{
    DEFAULT_PLUGIN_CAPABILITIES, HostThemePreset, MountedPluginMeta, capabilities_json,
    core::{
        dispatch_rpc, encode_host_bus_event, parse_mount_surface_payload,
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
}

/// Compiles a plugin's UTF-8 `frontend.js` source into an NSH [`Bundle`] with [`DEFAULT_PLUGIN_CAPABILITIES`].
pub fn build_plugin_bundle(source: String) -> anyhow::Result<Bundle> {
    let caps = capabilities_json(DEFAULT_PLUGIN_CAPABILITIES);

    Bundle::source(source)
        .with_capabilities_json(Some(&caps))
        .map_err(|err| anyhow::anyhow!("failed to configure plugin bundle: {err}"))
}

/// Mounts Canopy host params, RPC routing, nested surface mounting, and live event forwarding onto an NSH [`HostChannel`].
pub fn configure_host_channel(
    channel: &HostChannel,
    meta: &MountedPluginMeta,
    theme: HostThemePreset,
    client: CanopyClient,
    runtime: tokio::runtime::Handle,
    registrar: Arc<dyn SurfaceRegistrar>,
) -> PluginEventHandle {
    channel.set_params(plugin_host_params(theme, HostLinkStateWire::Disconnected));

    {
        let instance_id = meta.instance_id;
        let rpc_client = client.clone();
        let runtime = runtime.clone();

        channel.handle(HOST_CALL_RPC, move |call| {
            let payload = call.data().clone();
            let rpc_client = rpc_client.clone();

            runtime.spawn(async move {
                match dispatch_rpc(&rpc_client, instance_id, &payload).await {
                    Ok(value) => call.resolve(value),
                    Err(err) => call.reject(err),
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

    let mut subscription = client.subscribe(meta.instance_id);
    let channel_clone = channel.clone();

    let task = runtime.spawn(async move {
        while let Some(event) = subscription.next().await {
            if let Some((channel_name, payload)) = encode_host_bus_event(event) {
                let _ = channel_clone.send(channel_name, payload);
            }
        }
    });

    PluginEventHandle { task }
}

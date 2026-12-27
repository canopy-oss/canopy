use std::{collections::HashMap, future::Future, pin::Pin, sync::Arc};

use canopy_client::{CanopyClient, LiveObjectError};
use canopy_plugin::{
    host::{
        HOST_CALL_GET_USERS, HOST_CALL_LIST_USERS, HOST_CALL_LIVE_CLOSE, HOST_CALL_LIVE_MUTATE,
        HOST_CALL_LIVE_OPEN, HOST_CALL_LIVE_PRESENCE, HOST_CALL_LIVE_REDO, HOST_CALL_LIVE_UNDO,
        HOST_CALL_MOUNT_SURFACE, HOST_CALL_RPC, HOST_CALL_SET_RAIL_HIDDEN,
        HOST_CALL_UNMOUNT_SURFACE, HostAck, HostLinkStateWire, MountSurfaceResponse,
    },
    user::UserProfileWire,
};
use futures::StreamExt;
use nsh_engine::{Bundle, HostChannel};
use parking_lot::Mutex;

use crate::{
    DEFAULT_PLUGIN_CAPABILITIES, MountedPluginMeta, ThemeSettings, capabilities_json,
    core::{
        TenantSummaryWire, dispatch_get_users, dispatch_list_users, dispatch_rpc,
        encode_host_bus_event, encode_live_handle_event, live_open_snapshot_to_wire,
        live_undo_redo_to_wire, parse_live_close_payload, parse_live_mutate_payload,
        parse_live_open_payload, parse_live_presence_payload, parse_live_undo_redo_payload,
        parse_mount_surface_payload, parse_set_rail_hidden_payload, parse_unmount_surface_payload,
        plugin_host_params,
    },
};

#[derive(Default)]
struct LiveHandleRegistry {
    closed: bool,
    tasks: HashMap<String, tokio::task::JoinHandle<()>>,
}

/// Active event-bus and LiveObject subscription handles for a mounted plugin surface.
pub struct PluginEventHandle {
    task: tokio::task::JoinHandle<()>,
    client: CanopyClient,
    live_handles: Arc<Mutex<LiveHandleRegistry>>,
}

impl Drop for PluginEventHandle {
    fn drop(&mut self) {
        self.task.abort();

        let handles: Vec<(String, tokio::task::JoinHandle<()>)> = {
            let mut registry = self.live_handles.lock();
            registry.closed = true;

            registry.tasks.drain().collect()
        };

        for (handle_id, task) in handles {
            task.abort();
            self.client.live().close(&handle_id);
        }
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
#[allow(clippy::too_many_arguments)]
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
    let initial_link_state = match client.link_state() {
        canopy_client::HostLinkState::Connected => HostLinkStateWire::Connected,
        canopy_client::HostLinkState::Disconnected => HostLinkStateWire::Disconnected,
    };

    let initial_params = plugin_host_params(theme, initial_link_state, current_user, tenant);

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

    let live_handles: Arc<Mutex<LiveHandleRegistry>> =
        Arc::new(Mutex::new(LiveHandleRegistry::default()));

    {
        let live_client = client.clone();
        let live_handles = Arc::clone(&live_handles);
        let registrar = Arc::clone(&registrar);
        let channel_clone = channel.clone();
        let runtime = runtime.clone();

        channel.handle(HOST_CALL_LIVE_OPEN, move |call| {
            let (object_id, requested_handle_id) = match parse_live_open_payload(call.data()) {
                Ok(parsed) => parsed,
                Err(message) => {
                    call.reject(message);
                    return;
                }
            };

            let live_client = live_client.clone();
            let live_handles = Arc::clone(&live_handles);
            let registrar = Arc::clone(&registrar);
            let channel_clone = channel_clone.clone();
            let pump_runtime = runtime.clone();

            runtime.spawn(async move {
                match live_client
                    .live()
                    .open_with_handle_id(object_id, requested_handle_id)
                    .await
                {
                    Ok((snap, mut stream)) => {
                        let handle_id = snap.handle_id.clone();

                        {
                            let mut registry = live_handles.lock();

                            if registry.closed {
                                drop(registry);
                                live_client.live().close(&handle_id);
                                call.reject("surface unmounted while opening live object");

                                return;
                            }

                            let pump_handle_id = handle_id.clone();
                            let pump_channel = channel_clone.clone();

                            let pump = pump_runtime.spawn(async move {
                                while let Some(event) = stream.next().await {
                                    if let Some((name, payload)) =
                                        encode_live_handle_event(&pump_handle_id, event)
                                    {
                                        let _ = pump_channel.send(name, payload);
                                    }
                                }
                            });

                            registry.tasks.insert(handle_id, pump);
                        }

                        let wire = live_open_snapshot_to_wire(snap);

                        call.resolve(
                            serde_json::to_value(wire).expect("LiveOpenResponse serializes"),
                        );
                    }
                    Err(err) => {
                        if matches!(err, LiveObjectError::Unauthorized) {
                            registrar.on_unauthorized();
                        }

                        call.reject(err.to_string());
                    }
                }
            });
        });
    }

    {
        let live_client = client.clone();
        let live_handles = Arc::clone(&live_handles);

        channel.handle(HOST_CALL_LIVE_CLOSE, move |call| {
            let handle_id = match parse_live_close_payload(call.data()) {
                Ok(id) => id,
                Err(message) => {
                    call.reject(message);
                    return;
                }
            };

            if let Some(task) = live_handles.lock().tasks.remove(&handle_id) {
                task.abort();
            }

            live_client.live().close(&handle_id);
            call.resolve(serde_json::to_value(HostAck { ok: true }).expect("HostAck serializes"));
        });
    }

    {
        let live_client = client.clone();

        channel.handle(HOST_CALL_LIVE_MUTATE, move |call| {
            let (handle_id, ops, undo_group) = match parse_live_mutate_payload(call.data()) {
                Ok(parsed) => parsed,
                Err(message) => {
                    call.reject(message);
                    return;
                }
            };

            match live_client
                .live()
                .mutate(&handle_id, &ops, undo_group.as_deref())
            {
                Ok(()) => {
                    call.resolve(
                        serde_json::to_value(HostAck { ok: true }).expect("HostAck serializes"),
                    );
                }
                Err(err) => call.reject(err.to_string()),
            }
        });
    }

    {
        let live_client = client.clone();

        channel.handle(HOST_CALL_LIVE_UNDO, move |call| {
            let handle_id = match parse_live_undo_redo_payload(call.data()) {
                Ok(id) => id,
                Err(message) => {
                    call.reject(message);
                    return;
                }
            };

            match live_client.live().undo(&handle_id) {
                Ok(outcome) => {
                    call.resolve(
                        serde_json::to_value(live_undo_redo_to_wire(outcome))
                            .expect("LiveUndoRedoResponse serializes"),
                    );
                }
                Err(err) => call.reject(err.to_string()),
            }
        });
    }

    {
        let live_client = client.clone();

        channel.handle(HOST_CALL_LIVE_REDO, move |call| {
            let handle_id = match parse_live_undo_redo_payload(call.data()) {
                Ok(id) => id,
                Err(message) => {
                    call.reject(message);
                    return;
                }
            };

            match live_client.live().redo(&handle_id) {
                Ok(outcome) => {
                    call.resolve(
                        serde_json::to_value(live_undo_redo_to_wire(outcome))
                            .expect("LiveUndoRedoResponse serializes"),
                    );
                }
                Err(err) => call.reject(err.to_string()),
            }
        });
    }

    {
        let live_client = client.clone();

        channel.handle(HOST_CALL_LIVE_PRESENCE, move |call| {
            let (handle_id, state) = match parse_live_presence_payload(call.data()) {
                Ok(parsed) => parsed,
                Err(message) => {
                    call.reject(message);
                    return;
                }
            };

            match live_client.live().set_presence(&handle_id, &state) {
                Ok(()) => {
                    call.resolve(
                        serde_json::to_value(HostAck { ok: true }).expect("HostAck serializes"),
                    );
                }
                Err(err) => call.reject(err.to_string()),
            }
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

    PluginEventHandle {
        task,
        client,
        live_handles,
    }
}

#[cfg(test)]
mod tests {
    use std::{
        pin::Pin,
        sync::{Arc, Mutex as StdMutex},
        task::{Context, Poll},
    };

    use canopy_client::{
        CanopyClient, HostBusEvent, HostLinkState,
        api::MockCanopyApi,
        services::{
            events::{BoxEventStream, EventStreamError, MockEventConnector},
            live::MockLiveConnector,
            plugin_files::MockPluginFileClient,
            users::MockUserProfileCache,
        },
    };
    use canopy_plugin::user::{UserKindWire, UserProfileWire, UserRoleWire, UserStatusWire};
    use canopy_protocol::{
        PluginInstanceId, PluginName,
        events::{ClientMessage, ServerMessage},
    };
    use futures::{Sink, SinkExt, Stream, StreamExt, channel::mpsc};
    use nsh_engine::HostChannel;
    use serde_json::json;
    use uuid::Uuid;

    use super::*;

    struct TestRegistrar;

    impl SurfaceRegistrar for TestRegistrar {
        fn mount_surface(
            &self,
            _meta: MountedPluginMeta,
        ) -> Pin<Box<dyn Future<Output = Result<String, String>> + Send>> {
            Box::pin(async { Err("unsupported".to_owned()) })
        }

        fn unmount_surface(&self, _surface_id: String) {}
    }

    struct ChannelEventBus {
        inbound: mpsc::UnboundedReceiver<Result<ServerMessage, EventStreamError>>,
        outbound: mpsc::UnboundedSender<ClientMessage>,
    }

    impl Stream for ChannelEventBus {
        type Item = Result<ServerMessage, EventStreamError>;

        fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
            Pin::new(&mut self.inbound).poll_next(cx)
        }
    }

    impl Sink<ClientMessage> for ChannelEventBus {
        type Error = EventStreamError;

        fn poll_ready(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
        ) -> Poll<Result<(), Self::Error>> {
            Poll::Ready(Ok(()))
        }

        fn start_send(self: Pin<&mut Self>, item: ClientMessage) -> Result<(), Self::Error> {
            self.outbound
                .unbounded_send(item)
                .map_err(|err| EventStreamError::Transport(err.into()))
        }

        fn poll_flush(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
        ) -> Poll<Result<(), Self::Error>> {
            Poll::Ready(Ok(()))
        }

        fn poll_close(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
        ) -> Poll<Result<(), Self::Error>> {
            self.outbound.close_channel();
            Poll::Ready(Ok(()))
        }
    }

    fn test_user() -> UserProfileWire {
        UserProfileWire {
            id: Uuid::new_v4().to_string(),
            kind: UserKindWire::Human,
            role: UserRoleWire::Member,
            status: UserStatusWire::Active,
            display_name: "Alice".to_owned(),
            email: Some("alice@example.com".to_owned()),
            description: None,
        }
    }

    fn test_meta(instance_id: PluginInstanceId) -> MountedPluginMeta {
        MountedPluginMeta {
            instance_id,
            name: PluginName::new("@canopy/plugin-document").unwrap(),
        }
    }

    #[tokio::test]
    async fn configure_host_channel_seeds_disconnected_link_state_when_bus_offline() {
        let mut events = MockEventConnector::new();

        events
            .expect_connect()
            .returning(|| Err(EventStreamError::Transport(anyhow::anyhow!("offline"))));

        let client = CanopyClient::new(
            Arc::new(MockCanopyApi::new()),
            Arc::new(MockPluginFileClient::new()),
            None,
            Arc::new(events),
            Arc::new(MockLiveConnector::new()),
            Arc::new(MockUserProfileCache::new()),
        );

        let channel = HostChannel::new();
        let meta = test_meta(PluginInstanceId::from(Uuid::new_v4()));

        let _handle = configure_host_channel(
            &channel,
            &meta,
            ThemeSettings::default(),
            &test_user(),
            None,
            client,
            tokio::runtime::Handle::current(),
            Arc::new(TestRegistrar),
        );

        assert_eq!(
            channel.params().get("linkState"),
            Some(&json!("disconnected"))
        );
    }

    #[tokio::test]
    async fn configure_host_channel_seeds_connected_link_state_when_bus_already_connected() {
        let (mut server_tx, server_rx) = mpsc::unbounded();
        let (client_tx, mut client_rx) = mpsc::unbounded();

        let bus: StdMutex<Option<BoxEventStream>> =
            StdMutex::new(Some(Box::pin(ChannelEventBus {
                inbound: server_rx,
                outbound: client_tx,
            })));

        let mut events = MockEventConnector::new();

        events.expect_connect().once().returning(move || {
            bus.lock()
                .unwrap()
                .take()
                .ok_or_else(|| EventStreamError::Transport(anyhow::anyhow!("closed")))
        });

        let client = CanopyClient::new(
            Arc::new(MockCanopyApi::new()),
            Arc::new(MockPluginFileClient::new()),
            None,
            Arc::new(events),
            Arc::new(MockLiveConnector::new()),
            Arc::new(MockUserProfileCache::new()),
        );

        let parent_id = PluginInstanceId::from(Uuid::new_v4());
        let mut parent_sub = client.subscribe(parent_id);

        assert_eq!(
            client_rx.next().await,
            Some(ClientMessage::Subscribe {
                instance_id: parent_id,
            }),
        );

        server_tx
            .send(Ok(ServerMessage::Subscribed {
                instance_id: parent_id,
            }))
            .await
            .unwrap();

        assert_eq!(
            parent_sub.next().await,
            Some(HostBusEvent::HostLinkStateChange {
                state: HostLinkState::Connected,
            }),
        );

        let channel = HostChannel::new();
        let child_meta = test_meta(PluginInstanceId::from(Uuid::new_v4()));

        let _child_handle = configure_host_channel(
            &channel,
            &child_meta,
            ThemeSettings::default(),
            &test_user(),
            None,
            client,
            tokio::runtime::Handle::current(),
            Arc::new(TestRegistrar),
        );

        assert_eq!(channel.params().get("linkState"), Some(&json!("connected")));
    }
}

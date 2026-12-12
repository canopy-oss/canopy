mod rpc;

use std::{
    cell::RefCell,
    collections::HashMap,
    rc::Rc,
    sync::{Arc, Mutex},
};

pub use canopy_protocol::{
    events::{Event, HostBusEvent, HostLinkState},
    rpc::{PluginStatus, RpcCode, RpcError, RpcRequest, RpcResponse},
};
use dioxus::prelude::*;
use futures_channel::mpsc;
use futures_util::StreamExt;
pub use rpc::{PluginConnectError, PluginRpcClient};
use serde::de::DeserializeOwned;
use tracing::warn;
use uuid::Uuid;
use web_sys::wasm_bindgen::{JsCast, closure::Closure};

type EventCallback = Rc<RefCell<Box<dyn FnMut(&Event)>>>;

#[derive(Default)]
struct EventListenerRegistry {
    next_id: u64,
    listeners: HashMap<u64, EventCallback>,
}

impl EventListenerRegistry {
    fn register(&mut self, callback: impl FnMut(&Event) + 'static) -> u64 {
        let id = self.next_id;
        self.next_id += 1;

        self.listeners
            .insert(id, Rc::new(RefCell::new(Box::new(callback))));

        id
    }

    fn unregister(&mut self, id: u64) {
        self.listeners.remove(&id);
    }

    fn snapshot(&self) -> Vec<EventCallback> {
        self.listeners.values().cloned().collect()
    }
}

#[derive(Clone)]
struct HostEventContext {
    link_state: ReadSignal<HostLinkState>,
    listeners: Rc<RefCell<EventListenerRegistry>>,
}

#[derive(Clone)]
struct PluginAppEntry(fn() -> Element);

#[derive(Clone)]
struct EventReceiverSlot(Arc<Mutex<Option<mpsc::UnboundedReceiver<HostBusEvent>>>>);

/// Read the connected [`PluginRpcClient`] from Dioxus context and convert it into a typed client.
pub fn use_client<C: From<PluginRpcClient>>() -> C {
    C::from(use_context::<PluginRpcClient>())
}

/// Read the current [`HostLinkState`] as a reactive Dioxus signal.
pub fn use_host_link_state() -> ReadSignal<HostLinkState> {
    use_context::<HostEventContext>().link_state
}

/// Run `handler` on mount and whenever the [`HostLinkState`] changes.
pub fn use_on_host_link_change(mut handler: impl FnMut(HostLinkState) + 'static) {
    let link_state = use_host_link_state();

    use_effect(move || {
        handler(link_state());
    });
}

/// Register a listener for all incoming raw host bus [`Event`]s until this component unmounts.
pub fn use_raw_events(handler: impl FnMut(&Event) + 'static) {
    let listeners = use_context::<HostEventContext>().listeners;
    let id = use_hook(move || listeners.borrow_mut().register(handler));
    let cleanup_listeners = use_context::<HostEventContext>().listeners;

    use_drop(move || {
        cleanup_listeners.borrow_mut().unregister(id);
    });
}

/// Register a typed listener for tagged host bus events (`{ "name": ..., "payload": ... }`) until this component unmounts.
pub fn use_events<T>(mut handler: impl FnMut(T) + 'static)
where
    T: DeserializeOwned + 'static,
{
    use_raw_events(move |event| {
        let tagged = serde_json::json!({
            "name": event.name,
            "payload": event.payload,
        });

        match serde_json::from_value::<T>(tagged) {
            Ok(decoded) => handler(decoded),
            Err(error) => warn!(?error, event = %event.name, "failed to decode plugin event"),
        }
    });
}

#[component]
fn PluginRoot() -> Element {
    let app = use_context::<PluginAppEntry>().0;
    let receiver_slot = use_context::<EventReceiverSlot>();

    let mut link_state = use_signal(|| HostLinkState::Disconnected);
    let listeners = use_hook(|| Rc::new(RefCell::new(EventListenerRegistry::default())));

    use_context_provider(|| HostEventContext {
        link_state: link_state.into(),
        listeners: listeners.clone(),
    });

    let dispatch_listeners = listeners.clone();

    use_future(move || {
        let receiver = receiver_slot.0.lock().unwrap().take();
        let dispatch_listeners = dispatch_listeners.clone();

        async move {
            let Some(mut receiver) = receiver else {
                return;
            };

            while let Some(bus_event) = receiver.next().await {
                match bus_event {
                    HostBusEvent::HostLinkStateChange { state } => {
                        link_state.set(state);
                    }

                    HostBusEvent::PluginEvent { event } => {
                        let callbacks = dispatch_listeners.borrow().snapshot();

                        for callback in callbacks {
                            (callback.borrow_mut())(&event);
                        }
                    }
                }
            }
        }
    });

    app()
}

/// Launch a plugin after connecting to the top-level main host.
///
/// Components can access the connected client with `use_client`, host link state with
/// `use_host_link_state` / `use_on_host_link_change`, and events with `use_event` / `use_events`.
pub fn launch(app: fn() -> Element) {
    dioxus::logger::initialize_default();

    wasm_bindgen_futures::spawn_local(async move {
        let plugin_window = web_sys::window().expect("Plugin must be launched from a valid window");

        let host_window = plugin_window
            .top()
            .expect("failed to access main host window")
            .expect("plugin must have a main host window");

        let plugin_id: Uuid = plugin_window
            .location()
            .hash()
            .expect("unable to access plugin window location")
            .trim_start_matches("#")
            .parse()
            .expect("invalid plugin identifier found");

        // The host serves the plugin document on the same HTTP origin as the app.
        let host_origin = plugin_window
            .location()
            .origin()
            .expect("failed to read host origin");

        let (upstream_connection, event_rx) =
            PluginRpcClient::connect_with_events(plugin_id, host_origin, host_window)
                .await
                .expect("failed to connect plugin to main host");

        let close_client = upstream_connection.clone();

        let on_pagehide = Closure::<dyn FnMut()>::new(move || {
            close_client.close();
        });

        let _ = plugin_window
            .add_event_listener_with_callback("pagehide", on_pagehide.as_ref().unchecked_ref());

        on_pagehide.forget();

        LaunchBuilder::new()
            .with_context(upstream_connection)
            .with_context(PluginAppEntry(app))
            .with_context(EventReceiverSlot(Arc::new(Mutex::new(Some(event_rx)))))
            .launch(PluginRoot);
    });
}

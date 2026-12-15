use std::pin::pin;

use canopy_api_client::types;
use canopy_host_bridge::PluginHostBridge;
use canopy_plugin::PluginInstance;
use dioxus::prelude::*;
use futures_util::future;

use crate::host_bridge::{
    EventStreamLoopError, OutboundHostConnection, PluginHostBridgeConnection, WebsocketEventStream,
    WebsocketUrl,
};
use canopy_api_client::Error;

#[component]
pub fn CanopyHost(
    root_plugin: types::PluginInstance,
    mut session_expired: SyncSignal<bool>,
) -> Element {
    let client = use_context::<canopy_api_client::Client>();
    let mut mounted = use_signal(|| false);

    use_future(move || {
        let client = client.clone();

        async move {
            let window = web_sys::window().expect("app must be launched from a valid window");
            let url = WebsocketUrl::try_from(&window).expect("valid event websocket url");
            let bridge = PluginHostBridge::new(OutboundHostConnection::new(session_expired));

            let inbound_connection = PluginHostBridgeConnection::listen(window)
                .expect("failed to initialize plugin host bridge connection");

            mounted.set(true);

            let event_stream = WebsocketEventStream::new(url, client.clone());
            let rpc = pin!(bridge.serve_connection(inbound_connection));
            let events = pin!(event_stream.run(&bridge));

            match future::select(rpc, events).await {
                future::Either::Right((
                    EventStreamLoopError::BootstrapFailed(Error::ErrorResponse(response)),
                    _,
                )) if response.status() == 409 => {}
                _ => session_expired.set(true),
            }
        }
    });

    if mounted() {
        return rsx! {
            PluginInstance {
                instance_id: root_plugin.instance_id.to_string(),
                name: root_plugin.name,
                version: root_plugin.version,
                id: "canopy-root-plugin",
                style: "
                        position: fixed;
                        inset: 48px 0 0;
                        width: 100vw;
                        height: calc(100vh - 48px);
                        border: none;
                    ",
            }
        };
    }

    rsx! { div { "Loading..." } }
}

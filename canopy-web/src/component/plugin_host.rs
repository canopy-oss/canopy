use std::pin::pin;

use canopy_host_bridge::PluginHostBridge;
use canopy_plugin::PluginInstance;
use dioxus::prelude::*;
use futures_util::future;

use crate::host_bridge::{
    OutboundHostConnection, PluginHostBridgeConnection, WebsocketEventStream, WebsocketUrl,
};

use canopy_protocol::api::RootPluginResponse;

#[component]
pub fn CanopyHost(
    root_plugin: RootPluginResponse,
    mut session_expired: SyncSignal<bool>,
) -> Element {
    let mut mounted = use_signal(|| false);

    use_future(move || async move {
        let window = web_sys::window().expect("app must be launched from a valid window");
        let url = WebsocketUrl::try_from(&window).expect("valid event websocket url");
        let bridge = PluginHostBridge::new(OutboundHostConnection::new(session_expired));

        let inbound_connection = PluginHostBridgeConnection::listen(window)
            .expect("failed to initialize plugin host bridge connection");

        mounted.set(true);

        let event_stream = WebsocketEventStream::new(url);
        let rpc = pin!(bridge.serve_connection(inbound_connection));
        let events = pin!(event_stream.run(&bridge));

        future::select(rpc, events).await;

        session_expired.set(true);
    });

    if mounted() {
        return rsx! {
            PluginInstance {
                instance_id: root_plugin.instance_id,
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

use std::{cell::RefCell, sync::Arc};

use canopy_rpc::{RpcClient, RpcError, RpcRequest, RpcRequestBus, RpcResponse};
use dioxus::prelude::*;
use web_sys::{
    MessageChannel, MessagePort,
    wasm_bindgen::{JsCast, JsValue, closure::Closure},
};

/// Sends host requests to the backend using the HTTP server-function endpoint.
pub struct HostRequestBus;

impl RpcRequestBus for HostRequestBus {
    async fn send_request(&self, data: serde_json::Value) -> Result<serde_json::Value, RpcError> {
        crate::routes::rpc::request(data)
            .await
            .map_err(|error| RpcError::Transport(error.to_string()))
    }
}

pub type HostRpcClient = RpcClient<HostRequestBus>;
pub type SharedHostRpcClient = Arc<HostRpcClient>;

struct PluginConnection {
    port: MessagePort,
    _callback: Closure<dyn FnMut(web_sys::MessageEvent)>,
}

impl Drop for PluginConnection {
    fn drop(&mut self) {
        self.port.set_onmessage(None);
        self.port.close();
    }
}

pub fn launch(app: fn() -> Element) {
    let window = web_sys::window().expect("host requires a browser window");
    let client = Arc::new(HostRpcClient::new(HostRequestBus));
    let host_client = client.clone();
    let connection = RefCell::new(None::<PluginConnection>);
    let document = window.document().expect("host requires a document");

    let on_plugin_load = Closure::<dyn FnMut(_)>::new(move |event: web_sys::MessageEvent| {
        if event.data().as_string().as_deref() != Some("canopy::plugin::ready") {
            return;
        }

        // Sandboxed plugins have opaque origins. Authenticate by the actual
        // root iframe's window, never by trusting an arbitrary message source.
        let Some(parent) = document
            .get_element_by_id("canopy-root-plugin")
            .and_then(|element| element.dyn_into::<web_sys::HtmlIFrameElement>().ok())
            .and_then(|frame| frame.content_window())
        else {
            return;
        };
        if event.source().map(JsValue::from) != Some(JsValue::from(parent.clone())) {
            return;
        }

        let register = || -> Result<PluginConnection, JsValue> {
            let channel = MessageChannel::new()?;
            let port = channel.port1();
            let response_port = port.clone();
            let client = host_client.clone();
            let callback = Closure::<dyn FnMut(_)>::new(move |event: web_sys::MessageEvent| {
                let Ok(request) = serde_wasm_bindgen::from_value::<RpcRequest>(event.data()) else {
                    return;
                };
                let client = client.clone();
                let port = response_port.clone();
                wasm_bindgen_futures::spawn_local(async move {
                    let result = client
                        .send_request::<_, serde_json::Value>(request.data)
                        .await
                        .map_err(|error| error.to_string());
                    let response = RpcResponse {
                        request_id: request.request_id,
                        result,
                    };
                    match serde_wasm_bindgen::to_value(&response) {
                        Ok(message) => {
                            if let Err(error) = port.post_message(&message) {
                                web_sys::console::error_1(&error);
                            }
                        }
                        Err(error) => web_sys::console::error_1(&error.to_string().into()),
                    }
                });
            });
            port.set_onmessage(Some(callback.as_ref().unchecked_ref()));
            let registered = PluginConnection {
                port,
                _callback: callback,
            };
            let transfer = web_sys::js_sys::Array::new();
            transfer.push(&channel.port2());
            // Opaque-origin sandboxed frames require a wildcard target origin.
            parent.post_message_with_transfer(
                &"canopy::plugin::registered".into(),
                "*",
                &transfer,
            )?;
            Ok(registered)
        };
        match register() {
            Ok(registered) => *connection.borrow_mut() = Some(registered),
            Err(error) => web_sys::console::error_1(&error),
        }
    });

    window
        .add_event_listener_with_callback("message", on_plugin_load.as_ref().unchecked_ref())
        .expect("failed to add plugin registration event listener");
    // The registration listener and its current connection live for the page.
    on_plugin_load.forget();
    LaunchBuilder::new().with_context(client).launch(app);
}

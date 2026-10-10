use std::collections::HashMap;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use dioxus::prelude::*;
use uuid::Uuid;
use web_sys::MessagePort;
use web_sys::wasm_bindgen::closure::Closure;
use web_sys::wasm_bindgen::{JsCast, JsValue};

type SharedRpcClient = Rc<PluginRpcClient>;

fn main() {
    dioxus::launch(PluginRoot);
}

#[component]
fn PluginRoot() -> Element {
    rsx! {
        SuspenseBoundary {
            fallback: |_| rsx! { p { "Loading..." } },
            RpcProvider {}
        }
    }
}

#[component]
fn RpcProvider() -> Element {
    let client = use_resource(initialize_rpc_client).suspend()?;
    let client = match &*client.read() {
        Ok(client) => client.clone(),
        Err(err) => return rsx! { p { "Failed to connect: {err}" } },
    };

    // This is not a hook: publish the required client only after initialization.
    provide_context(client);
    rsx! { App {} }
}

struct RegistrationListener {
    window: web_sys::Window,
    callback: Closure<dyn FnMut(web_sys::MessageEvent)>,
}

impl Drop for RegistrationListener {
    fn drop(&mut self) {
        let _ = self
            .window
            .remove_event_listener_with_callback("message", self.callback.as_ref().unchecked_ref());
    }
}

async fn initialize_rpc_client() -> Result<SharedRpcClient, RpcError> {
    let window = web_sys::window().unwrap();
    let (sender, receiver) = futures::channel::oneshot::channel();
    let mut sender = Some(sender);

    let on_plugin_load = Closure::<dyn FnMut(_)>::new(move |event: web_sys::MessageEvent| {
        let Ok(port) = event.ports().get(0).dyn_into::<MessagePort>() else {
            return;
        };

        if let Some(sender) = sender.take() {
            let _ = sender.send(port);
        }
    });

    window.add_event_listener_with_callback("message", on_plugin_load.as_ref().unchecked_ref())?;

    // Unregister on completion or if Dioxus cancels the initialization future.
    let _listener = RegistrationListener {
        window: window.clone(),
        callback: on_plugin_load,
    };

    let message = "canopy::plugin::ready".to_string();
    let parent_origin = window.location().origin()?;

    window
        .parent()?
        .unwrap()
        .post_message(&message.into(), &parent_origin)?;

    let port = receiver.await.map_err(|_| RpcError::Canceled)?;
    Ok(Rc::new(PluginRpcClient::new(port)))
}

#[component]
fn App() -> Element {
    let rpc_client = use_context::<SharedRpcClient>();
    let mut last_result = use_signal(|| None::<String>);

    rsx! {
        button {
            onclick: move |_| {
                let client = rpc_client.clone();
                async move {
                    let request = EchoRequest { message: "message sent!".to_string() };

                    match echo_rpc_call(&client, request).await {
                        Ok(response) => {
                            last_result.set(Some(response.message));
                        },
                        Err(err) => {
                            last_result.set(Some(format!("failed! {err:?}")));
                        }
                    }
                }
            },
            "Test RPC Function"
        }

        if let Some(value) = last_result() {
            p { "{value}" }
        }
    }
}

#[derive(Debug, serde::Serialize)]
struct EchoRequest {
    message: String,
}

#[derive(Debug, serde::Deserialize)]
struct EchoResponse {
    message: String,
}

async fn echo_rpc_call(
    client: &PluginRpcClient,
    request: EchoRequest,
) -> Result<EchoResponse, RpcError> {
    client.send_request(request).await
}

#[derive(Debug, serde::Serialize)]
struct RpcRequest {
    request_id: Uuid,
    #[serde(with = "serde_wasm_bindgen::preserve")]
    data: JsValue,
}

#[derive(Debug, serde::Deserialize)]
struct RpcResponse {
    request_id: Uuid,
    #[serde(with = "serde_wasm_bindgen::preserve")]
    data: JsValue,
}

type ActiveRequestCache = Arc<Mutex<HashMap<Uuid, futures::channel::oneshot::Sender<RpcResponse>>>>;

#[derive(Debug, thiserror::Error)]
enum RpcError {
    #[error("encoding error: {0}")]
    EncodingError(anyhow::Error),
    #[error("web engine error: {0:?}")]
    WebEngineError(JsValue),
    #[error("request aborted")]
    Canceled,
}

impl From<serde_wasm_bindgen::Error> for RpcError {
    fn from(value: serde_wasm_bindgen::Error) -> Self {
        Self::EncodingError(anyhow::Error::from(value))
    }
}

impl From<JsValue> for RpcError {
    fn from(value: JsValue) -> Self {
        Self::WebEngineError(value)
    }
}

struct PluginRpcClient {
    sender: MessagePort,
    active_requests: ActiveRequestCache,
    _on_message: Closure<dyn FnMut(web_sys::MessageEvent)>,
}

impl PluginRpcClient {
    pub fn new(port: MessagePort) -> Self {
        let requests = ActiveRequestCache::default();
        let request_cloned = requests.clone();

        let on_message = Closure::<dyn FnMut(_)>::new(move |event: web_sys::MessageEvent| {
            let Ok(response) = serde_wasm_bindgen::from_value::<RpcResponse>(event.data()) else {
                web_sys::console::log_1(&"failed to decode rpc response".to_string().into());
                return;
            };

            let mut request_locked = request_cloned.lock().unwrap();

            let Some(active_request) = request_locked.remove(&response.request_id) else {
                web_sys::console::log_1(
                    &"message received with no active request".to_string().into(),
                );
                return;
            };

            let _ = active_request.send(response).inspect_err(|_| {
                web_sys::console::log_1(&"error sending rpc response".to_string().into());
            });
        });

        port.set_onmessage(Some(on_message.as_ref().unchecked_ref()));

        Self {
            sender: port,
            active_requests: requests,
            _on_message: on_message,
        }
    }

    pub async fn send_request<P: serde::Serialize, R: serde::de::DeserializeOwned>(
        &self,
        data: P,
    ) -> Result<R, RpcError> {
        let request_id = Uuid::new_v4();
        let data = serde_wasm_bindgen::to_value(&data)?;

        let request = RpcRequest { request_id, data };

        let (sender, receiver) = futures::channel::oneshot::channel();

        self.active_requests
            .lock()
            .unwrap()
            .insert(request_id, sender);

        self.sender
            .post_message(&serde_wasm_bindgen::to_value(&request)?)?;

        let result =
            serde_wasm_bindgen::from_value(receiver.await.map_err(|_| RpcError::Canceled)?.data)?;

        Ok(result)
    }
}

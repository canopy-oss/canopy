#[cfg(feature = "web")]
use canopy_plugin::{PluginRpcClient, web::rpc::RpcError};
#[cfg(feature = "web")]
use dioxus::prelude::*;

mod protocol;

#[cfg(feature = "server")]
mod server;

#[cfg(feature = "web")]
use protocol::{EchoRequest, EchoResponse};

fn main() {
    #[cfg(feature = "web")]
    canopy_plugin::launch(App);
}

#[cfg(feature = "web")]
async fn echo_rpc_call(
    client: &PluginRpcClient,
    request: EchoRequest,
) -> Result<EchoResponse, RpcError> {
    client.send_request("echo", request).await
}

#[cfg(feature = "web")]
#[component]
fn App() -> Element {
    let rpc_client = use_context::<PluginRpcClient>();
    let mut last_result = use_signal(|| None::<String>);
    let mut message = use_signal(|| "message sent!".to_string());

    rsx! {
        input {
            aria_label: "Echo message",
            value: "{message}",
            oninput: move |event| message.set(event.value()),
        }
        button {
            onclick: move |_| {
                let client = rpc_client.clone();
                async move {
                    let request = EchoRequest { message: message() };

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

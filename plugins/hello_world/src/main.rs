use canopy_plugin::{PluginRpcClient, RpcError, SharedRpcClient};
use dioxus::prelude::*;

fn main() {
    canopy_plugin::launch(App);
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

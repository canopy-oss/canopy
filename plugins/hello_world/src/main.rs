use canopy_client_plugin::canopy::client_plugin::rpc::*;
use canopy_client_plugin::canopy::client_plugin::rpc_client::rpc_request;
use dioxus::prelude::*;

fn main() {
    dioxus::launch(App);
}

#[component]
fn App() -> Element {
    let mut last_result = use_signal(|| None::<String>);

    rsx! {
        button {
            onclick: move |_| async move {
                let request = Request { data: "message sent!".to_string() };

                match rpc_request(request).await {
                    Ok(response) => {
                        last_result.set(Some(response.data));
                    },
                    Err(err) => {
                        last_result.set(Some(format!("failed! {err:?}")));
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

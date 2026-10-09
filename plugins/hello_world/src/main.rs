use canopy_client_plugin::canopy::client_plugin::rpc::*;
use canopy_client_plugin::canopy::client_plugin::rpc_client::rpc_request;
use dioxus::prelude::*;
use web_sys::wasm_bindgen::JsCast;
use web_sys::wasm_bindgen::closure::Closure;

fn main() {
    let window = web_sys::window().unwrap();

    let on_plugin_load = Closure::<dyn FnMut(_)>::new(move |event: web_sys::MessageEvent| {
        web_sys::console::log_1(&format!("Received event: {event:?}").into());
    });

    window
        .add_event_listener_with_callback("message", on_plugin_load.as_ref().unchecked_ref())
        .expect("failed to add plugin registration event listener");

    on_plugin_load.forget();

    let message = "canopy::plugin::ready".to_string();
    // The sandbox makes window.origin opaque ("null"). The host serves this
    // plugin at the same URL origin, which remains available through Location.
    let parent_origin = window.location().origin().expect("plugin URL origin");

    window
        .parent()
        .unwrap()
        .unwrap()
        .post_message(&message.into(), &parent_origin)
        .expect("failed to register");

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

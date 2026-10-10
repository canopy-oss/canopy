use dioxus::prelude::Element;
use web_sys::wasm_bindgen::{JsCast, closure::Closure};

pub fn launch(app: fn() -> Element) {
    web_sys::console::log_1(&"started canopy client".to_string().into());

    let window = web_sys::window().unwrap();

    let on_plugin_load = Closure::<dyn FnMut(_)>::new(move |event: web_sys::MessageEvent| {
        web_sys::console::log_1(&format!("Received event: {event:?}").into());
    });

    window
        .add_event_listener_with_callback("message", on_plugin_load.as_ref().unchecked_ref())
        .expect("failed to add plugin registration event listener");

    on_plugin_load.forget();

    dioxus::launch(app);
}

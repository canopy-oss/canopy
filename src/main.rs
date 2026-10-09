mod app;

#[cfg(not(feature = "server"))]
use web_sys::wasm_bindgen::{JsCast, closure::Closure};

fn main() {
    #[cfg(feature = "server")]
    dioxus::serve(|| async move {
        let backend = canopy_server::router().await?;
        Ok(dioxus::server::router(app::CanopyHost).merge(backend))
    });

    #[cfg(not(feature = "server"))]
    {
        web_sys::console::log_1(&"started canopy client".to_string().into());

        let window = web_sys::window().unwrap();

        let on_plugin_load = Closure::<dyn FnMut(_)>::new(move |event: web_sys::MessageEvent| {
            web_sys::console::log_1(&format!("Received event: {event:?}").into());
        });

        window
            .add_event_listener_with_callback("message", on_plugin_load.as_ref().unchecked_ref())
            .expect("failed to add plugin registration event listener");

        on_plugin_load.forget();

        dioxus::launch(app::CanopyHost);
    }
}

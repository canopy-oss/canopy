use dioxus::prelude::*;

fn main() {
    dioxus::launch(App);
}

#[component]
fn App() -> Element {
    use_effect(|| {
        let _ = document::eval(include_str!("../canopy-server/static/host.js"));
    });
    rsx! { div { id: "plugin-host", "Loading plugin…" } }
}

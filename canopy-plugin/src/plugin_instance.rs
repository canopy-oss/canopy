use dioxus::prelude::*;

/// Embed an installed plugin instance. The name uses the `namespace/plugin` format.
#[component]
pub fn PluginInstance(
    #[props(into)] instance_id: String,
    #[props(into)] name: String,
    #[props(into)] version: String,
    #[props(into)] id: Option<String>,
    #[props(into)] class: Option<String>,
    #[props(into)] style: Option<String>,
    #[props(into)] title: Option<String>,
) -> Element {
    let src = format!("/plugins/{name}/{version}/#{instance_id}");
    let title = title.unwrap_or_else(|| format!("{name} {version}"));

    rsx! {
        iframe {
            // Switching instances of the same plugin must start a new document and handshake.
            key: "{instance_id}",
            id,
            class,
            style,
            src,
            title,
            referrerpolicy: "no-referrer",
            "sandbox": "allow-scripts allow-forms",
        }
    }
}

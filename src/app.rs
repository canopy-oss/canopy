use dioxus::prelude::*;

#[component]
pub fn CanopyHost() -> Element {
    let root_plugin = use_root_plugin();

    match &*root_plugin.read_unchecked() {
        Some(Ok(plugin)) => rsx! {
            iframe {
                src: "{plugin.entrypoint}",
                title: "{plugin.name} {plugin.version}",
                referrerpolicy: "no-referrer",
                "sandbox": "allow-scripts",
                style: "
                    position: fixed;
                    inset: 0;
                    width: 100vw;
                    height: 100vh;
                    border: none;
                 ",
            }
        },
        Some(Err(err)) => rsx! {
            div { "Failed to load root plugin: {err}" }
        },
        None => rsx! {
            div { "Loading..." }
        },
    }
}

#[derive(Debug, serde::Deserialize)]
pub struct PluginDescriptor {
    entrypoint: String,
    name: String,
    version: String,
}

// Effects run only on the client, so SSR never calls browser APIs or fetches
// the server's own HTTP endpoint. Both targets initially render the same UI.
pub fn use_root_plugin() -> Signal<Option<Result<PluginDescriptor, String>>> {
    let root_plugin = use_signal(|| None::<Result<PluginDescriptor, String>>);
    use_effect(move || {
        #[cfg(not(feature = "server"))]
        {
            let mut root_plugin = root_plugin;
            spawn(async move {
                let origin = web_sys::window().expect("browser window").origin();
                let result = async {
                    reqwest::get(format!("{origin}/api/runtime/root"))
                        .await?
                        .json::<PluginDescriptor>()
                        .await
                }
                .await
                .map_err(|error: reqwest::Error| error.to_string());
                root_plugin.set(Some(result));
            });
        }
    });
    root_plugin
}

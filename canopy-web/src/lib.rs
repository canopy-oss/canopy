mod component;
mod host_bridge;

use dioxus::prelude::*;

use component::home::Home;
use component::oauth::OAuthConsent;

#[derive(Clone, Debug, PartialEq, Routable)]
enum Route {
    #[route("/")]
    Home {},
    #[route("/oauth/consent?:txn")]
    OAuthConsent { txn: String },
}

#[component]
pub fn App() -> Element {
    let origin = web_sys::window()
        .expect("app must be launched from a valid window")
        .location()
        .origin()
        .expect("window must have an origin");
    let client = canopy_api_client::Client::new(&origin)
        .expect("failed to initialize the browser HTTP client");

    use_context_provider(|| client);

    rsx! { Router::<Route> {} }
}

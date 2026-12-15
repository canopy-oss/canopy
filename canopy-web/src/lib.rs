mod api;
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
    rsx! { Router::<Route> {} }
}

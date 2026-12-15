use canopy_api_client::Error;
use dioxus::prelude::*;

#[component]
pub fn LoginForm(return_path: Option<String>) -> Element {
    let client = use_context::<canopy_api_client::Client>();
    let mut tenant_slug = use_signal(|| "acme".to_owned());
    let mut error = use_signal(|| None::<String>);
    let mut submitting = use_signal(|| false);

    rsx! {
        main { style:"min-height:100vh;display:grid;place-items:center;background:#f5f6f8;font-family:system-ui;color:#172033;",
            form { style:"width:320px;padding:32px;background:white;border:1px solid #e0e4eb;border-radius:12px;",
                onsubmit: move |event| {
                    event.prevent_default();
                    let return_path = return_path.clone();
                    let client = client.clone();

                    async move {
                        submitting.set(true);
                        error.set(None);
                        match client.login_tenant(return_path.as_deref(), &tenant_slug()).await {
                            Ok(login) => {
                                let login = login.into_inner();
                                if let Some(window) = web_sys::window()
                                    && let Err(navigation_error) = window.location().set_href(&login.authorization_url)
                                {
                                    error.set(Some(format!("Unable to open identity provider: {navigation_error:?}")));
                                }
                            }
                            Err(Error::ErrorResponse(login_error)) => {
                                error.set(Some(login_error.message.clone()));
                            }
                            Err(login_error) => error.set(Some(login_error.to_string())),
                        }
                        submitting.set(false);
                    }
                },
                h1 { style:"margin-top:0;", "Sign in to Canopy" }
                label { r#for:"tenant-slug", "Tenant" }
                input { id:"tenant-slug", name:"tenant_slug", required:true, value:"{tenant_slug}", autocomplete:"organization", disabled:submitting(),
                    style:"width:100%;box-sizing:border-box;margin:8px 0 20px;padding:10px;border:1px solid #bac3d1;border-radius:6px;font:inherit;",
                    oninput:move |event|tenant_slug.set(event.value()),
                }
                button { r#type:"submit", disabled:submitting(),style:"width:100%;padding:10px;border:0;border-radius:6px;background:#243c64;color:white;font:inherit;cursor:pointer;",
                    if submitting() { "Opening identity provider…" } else { "Sign in" }
                }
                if let Some(message) = error() { p { role:"alert",style:"color:#a02030;", "{message}" } }
            }
        }
    }
}

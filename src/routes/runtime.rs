use dioxus::prelude::*;

#[cfg(feature = "server")]
use {axum::Extension, canopy_services::runtime::RuntimeService, std::sync::Arc};

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RootPluginResponse {
    pub name: String,
    pub version: String,
    pub entrypoint: String,
    pub instance_id: Option<String>,
}

#[cfg(feature = "server")]
impl From<canopy_services::runtime::RootPlugin> for RootPluginResponse {
    fn from(plugin: canopy_services::runtime::RootPlugin) -> Self {
        Self {
            entrypoint: format!("/plugins/{}/{}/", plugin.name, plugin.version),
            name: plugin.name,
            version: plugin.version,
            instance_id: plugin.instance_id,
        }
    }
}

#[get("/api/runtime/root", runtime: Extension<Arc<RuntimeService>>)]
pub async fn root() -> Result<RootPluginResponse> {
    if let Some(context) = FullstackContext::current() {
        context.add_response_header(
            axum::http::header::CACHE_CONTROL,
            axum::http::HeaderValue::from_static("no-cache"),
        );
    }

    Ok(runtime.root_plugin().into())
}

use dioxus::prelude::*;

#[cfg(feature = "server")]
use {
    axum::{Extension, Json, Router, routing::get},
    canopy_services::runtime::RuntimeService,
    std::sync::Arc,
};

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RootPluginResponse {
    pub name: String,
    pub version: String,
    pub entrypoint: String,
    pub instance_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct HealthResponse {
    pub status: String,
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

#[cfg(feature = "server")]
impl From<canopy_services::runtime::Health> for HealthResponse {
    fn from(health: canopy_services::runtime::Health) -> Self {
        Self {
            status: health.status,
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

#[cfg(feature = "server")]
pub fn router() -> Router {
    Router::new().route("/api/health", get(health))
}

#[cfg(feature = "server")]
async fn health(Extension(runtime): Extension<Arc<RuntimeService>>) -> Json<HealthResponse> {
    Json(runtime.health().into())
}

use dioxus::prelude::*;

#[cfg(feature = "server")]
use {
    axum::{Extension, Json, Router, extract::Path, routing::get},
    canopy_services::runtime::RuntimeService,
    std::sync::Arc,
};

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RootPluginResponse {
    pub name: String,
    pub version: String,
    pub digest: String,
    pub entrypoint: String,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct HealthResponse {
    pub status: String,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct GreetingResponse {
    pub message: String,
}

#[cfg(feature = "server")]
impl From<canopy_services::runtime::RootPlugin> for RootPluginResponse {
    fn from(plugin: canopy_services::runtime::RootPlugin) -> Self {
        Self {
            entrypoint: format!("/plugins/{}/{}/", plugin.name, plugin.version),
            name: plugin.name,
            version: plugin.version,
            digest: plugin.digest,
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

#[cfg(feature = "server")]
impl From<canopy_services::runtime::Greeting> for GreetingResponse {
    fn from(greeting: canopy_services::runtime::Greeting) -> Self {
        Self {
            message: greeting.message,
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
    Ok(runtime.root_plugin().await?.into())
}

#[cfg(feature = "server")]
pub fn router() -> Router {
    Router::new()
        .route("/api/health", get(health))
        .route("/api/hello", get(greet_default))
        .route("/api/hello/{name}", get(greet))
}

#[cfg(feature = "server")]
async fn health(Extension(runtime): Extension<Arc<RuntimeService>>) -> Json<HealthResponse> {
    Json(runtime.health().into())
}

#[cfg(feature = "server")]
async fn greet_default(
    Extension(runtime): Extension<Arc<RuntimeService>>,
) -> Json<GreetingResponse> {
    Json(runtime.greet(None).into())
}

#[cfg(feature = "server")]
async fn greet(
    Extension(runtime): Extension<Arc<RuntimeService>>,
    Path(name): Path<String>,
) -> Json<GreetingResponse> {
    Json(runtime.greet(Some(&name)).into())
}

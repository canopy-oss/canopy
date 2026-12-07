use super::user::CurrentUserResponse;
use dioxus::prelude::*;

#[cfg(feature = "server")]
use {
    super::extractors::session::AuthenticatedSession,
    axum::{
        Extension,
        http::{HeaderValue, StatusCode, header},
    },
    canopy_services::bootstrap::{BootstrapService, BootstrapServiceError, ClientBootstrap},
    std::sync::Arc,
};

#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct ClientBootstrapResponse {
    pub user_profile: CurrentUserResponse,
    pub tenant_info: TenantResponse,
    pub root_plugin: Option<RootPluginResponse>,
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct TenantResponse {
    pub id: String,
    pub slug: String,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RootPluginResponse {
    pub instance_id: String,
    pub name: String,
    pub version: String,
}

#[cfg(feature = "server")]
impl From<ClientBootstrap> for ClientBootstrapResponse {
    fn from(bootstrap: ClientBootstrap) -> Self {
        Self {
            user_profile: bootstrap.user_profile.into(),
            tenant_info: TenantResponse {
                id: bootstrap.tenant_info.id.to_string(),
                slug: bootstrap.tenant_info.slug.into(),
            },
            root_plugin: bootstrap.root_plugin.map(|plugin| RootPluginResponse {
                instance_id: plugin.instance_id.to_string(),
                name: plugin.name.to_string(),
                version: plugin.version.to_string(),
            }),
        }
    }
}

#[get("/api/client/bootstrap", session: AuthenticatedSession, bootstrap: Extension<Arc<BootstrapService>>)]
pub async fn client_bootstrap() -> Result<ClientBootstrapResponse, HttpError> {
    if let Some(context) = FullstackContext::current() {
        context.add_response_header(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }

    bootstrap
        .client_bootstrap_info(session.tenant_id(), session.user_id())
        .await
        .map(Into::into)
        .map_err(convert_bootstrap_error)
}

#[cfg(feature = "server")]
fn convert_bootstrap_error(error: BootstrapServiceError) -> HttpError {
    let (status, message) = match error {
        BootstrapServiceError::UserNotFound | BootstrapServiceError::TenantNotFound => {
            (StatusCode::UNAUTHORIZED, "Authentication is required")
        }
        BootstrapServiceError::Internal(_) => (StatusCode::INTERNAL_SERVER_ERROR, ""),
    };

    HttpError::new(status, message)
}

#[cfg(all(test, feature = "server"))]
mod tests;

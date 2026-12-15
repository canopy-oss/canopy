use axum::{Extension, Json, Router, http::StatusCode, routing::get};
use canopy_protocol::api::{ClientBootstrapResponse, RootPluginResponse, TenantResponse};
use canopy_services::bootstrap::{BootstrapService, BootstrapServiceError};
use std::sync::Arc;

use super::{ApiError, extractors::session::AuthenticatedSession, no_store, user::public_profile};

pub fn router() -> Router {
    no_store(Router::new().route("/api/client/bootstrap", get(client_bootstrap)))
}

async fn client_bootstrap(
    session: AuthenticatedSession,
    Extension(service): Extension<Arc<BootstrapService>>,
) -> Result<Json<ClientBootstrapResponse>, ApiError> {
    let bootstrap = service
        .client_bootstrap_info(session.tenant_id(), session.user_id())
        .await?;

    Ok(Json(ClientBootstrapResponse {
        user_profile: public_profile(bootstrap.user_profile),
        tenant_info: TenantResponse {
            id: bootstrap.tenant_info.id.to_string(),
            slug: bootstrap.tenant_info.slug.into(),
        },
        root_plugin: bootstrap.root_plugin.map(|plugin| RootPluginResponse {
            instance_id: plugin.instance_id.to_string(),
            name: plugin.name.to_string(),
            version: plugin.version.to_string(),
        }),
    }))
}

impl From<BootstrapServiceError> for ApiError {
    fn from(error: BootstrapServiceError) -> Self {
        let (status, message) = match error {
            BootstrapServiceError::UserNotFound | BootstrapServiceError::TenantNotFound => {
                (StatusCode::UNAUTHORIZED, "Authentication is required")
            }
            BootstrapServiceError::Internal(_) => (StatusCode::INTERNAL_SERVER_ERROR, ""),
        };

        Self::new(status, message)
    }
}

#[cfg(test)]
mod tests;

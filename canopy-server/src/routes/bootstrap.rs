use axum::{Extension, Json, http::StatusCode};
use canopy_protocol::api::{
    ClientBootstrapResponse, ErrorResponse, RootPluginResponse, TenantResponse,
};
use canopy_services::bootstrap::{BootstrapService, BootstrapServiceError};
use std::sync::Arc;
use utoipa_axum::{router::OpenApiRouter, routes};

use crate::routes::user::public_profile;

use super::{ApiError, extractors::session::AuthenticatedSession, no_store};

pub fn router() -> OpenApiRouter {
    no_store(OpenApiRouter::default().routes(routes!(client_bootstrap)))
}

/// Load the signed-in user, tenant and root plugin.
#[utoipa::path(
    get,
    path = "/api/client/bootstrap",
    tag = "client",
    operation_id = "client_bootstrap",
    security(("session" = []), ("bearer" = [])),
    responses(
        (status = 200, description = "Client session", body = ClientBootstrapResponse),
        (status = 401, description = "Authentication required", body = ErrorResponse),
        (status = 409, description = "Tenant setup is incomplete", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse),
    )
)]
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
        root_plugin: RootPluginResponse {
            instance_id: bootstrap.root_plugin.instance_id.to_string(),
            name: bootstrap.root_plugin.name.to_string(),
            version: bootstrap.root_plugin.version.to_string(),
        },
    }))
}

impl From<BootstrapServiceError> for ApiError {
    fn from(error: BootstrapServiceError) -> Self {
        let (status, message) = match error {
            BootstrapServiceError::UserNotFound | BootstrapServiceError::TenantNotFound => {
                (StatusCode::UNAUTHORIZED, "Authentication is required")
            }
            BootstrapServiceError::Internal(_) => (StatusCode::INTERNAL_SERVER_ERROR, ""),
            BootstrapServiceError::TenantMissingSetup => {
                (StatusCode::CONFLICT, "tenant has not yet been configured")
            }
        };

        Self::new(status, message)
    }
}

#[cfg(test)]
mod tests;

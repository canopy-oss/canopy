use axum::{Extension, Json, http::StatusCode};
use canopy_services::bootstrap::{BootstrapService, BootstrapServiceError};
use std::sync::Arc;
use utoipa_axum::{router::OpenApiRouter, routes};

use super::{
    ApiError, ErrorResponse, extractors::session::AuthenticatedSession, no_store,
    rpc::PluginInstance, tenant::TenantInfo, user::UserProfile,
};

#[derive(Debug, serde::Serialize, utoipa::ToSchema)]
struct ClientBootstrap {
    user_profile: UserProfile,
    tenant_info: TenantInfo,
    root_plugin: PluginInstance,
}

impl From<canopy_services::bootstrap::ClientBootstrap> for ClientBootstrap {
    fn from(value: canopy_services::bootstrap::ClientBootstrap) -> Self {
        Self {
            user_profile: value.user_profile.into(),
            tenant_info: value.tenant_info.into(),
            root_plugin: value.root_plugin.into(),
        }
    }
}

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
        (status = 200, description = "Client session", body = ClientBootstrap),
        (status = 401, description = "Authentication required", body = ErrorResponse),
        (status = 409, description = "Tenant setup is incomplete", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse),
    )
)]
async fn client_bootstrap(
    session: AuthenticatedSession,
    Extension(service): Extension<Arc<BootstrapService>>,
) -> Result<Json<ClientBootstrap>, ApiError> {
    let bootstrap = service
        .client_bootstrap_info(session.tenant_id(), session.user_id())
        .await?;

    Ok(Json(bootstrap.into()))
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

use super::{ApiError, extractors::session::AuthenticatedSession, no_store};
use axum::{Extension, Json, http::StatusCode};
use canopy_protocol::api::{CurrentUserResponse, ErrorResponse, Role};
use canopy_services::user::{PublicUserProfile, UserRole, UserService, UserServiceError};
use std::sync::Arc;
use utoipa_axum::{router::OpenApiRouter, routes};

pub fn router() -> OpenApiRouter {
    no_store(OpenApiRouter::default().routes(routes!(me)))
}

/// Read the signed-in user profile.
#[utoipa::path(
    get,
    path = "/api/user/me",
    tag = "user",
    operation_id = "me",
    security(("session" = []), ("bearer" = [])),
    responses(
        (status = 200, description = "Public user profile", body = CurrentUserResponse),
        (status = 401, description = "Authentication required", body = ErrorResponse),
        (status = 403, description = "Access denied", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse),
    )
)]
async fn me(
    session: AuthenticatedSession,
    Extension(users): Extension<Arc<UserService>>,
) -> Result<Json<CurrentUserResponse>, ApiError> {
    let profile = users
        .get_public_profile(session.tenant_id(), session.user_id())
        .await?;

    Ok(Json(public_profile(profile)))
}

pub(super) fn public_profile(profile: PublicUserProfile) -> CurrentUserResponse {
    CurrentUserResponse {
        user_id: profile.user_id.to_string(),
        role: match profile.role {
            UserRole::Member => Role::Member,
            UserRole::Admin => Role::Admin,
            UserRole::Owner => Role::Owner,
        },
        display_name: profile.display_name,
        email: profile.email,
        email_verified: profile.email_verified,
        avatar_url: profile.avatar_url,
    }
}

impl From<UserServiceError> for ApiError {
    fn from(error: UserServiceError) -> Self {
        match error {
            UserServiceError::NotFound => {
                Self::new(StatusCode::UNAUTHORIZED, "Authentication is required")
            }
            UserServiceError::InactiveUser => Self::new(StatusCode::FORBIDDEN, "User is inactive"),
            UserServiceError::Repository(_) => Self::new(StatusCode::INTERNAL_SERVER_ERROR, ""),
        }
    }
}

#[cfg(test)]
mod tests;

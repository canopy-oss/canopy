use super::{
    ApiError, ErrorResponse,
    extractors::session::{ApiPrincipal, ApiRead},
    no_store,
};
use axum::{Extension, Json, http::StatusCode};
use canopy_services::user::{UserService, UserServiceError};
use std::sync::Arc;
use utoipa_axum::{router::OpenApiRouter, routes};

#[derive(Debug, serde::Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
enum UserKind {
    Human,
    ServiceAccount,
}

impl From<canopy_server_repositories::users::UserKind> for UserKind {
    fn from(value: canopy_server_repositories::users::UserKind) -> Self {
        match value {
            canopy_server_repositories::users::UserKind::Human => Self::Human,
            canopy_server_repositories::users::UserKind::ServiceAccount => Self::ServiceAccount,
        }
    }
}

#[derive(Debug, serde::Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
enum UserRole {
    Member,
    Admin,
    Owner,
}

impl From<canopy_services::user::UserRole> for UserRole {
    fn from(value: canopy_services::user::UserRole) -> Self {
        match value {
            canopy_services::user::UserRole::Member => Self::Member,
            canopy_services::user::UserRole::Admin => Self::Admin,
            canopy_services::user::UserRole::Owner => Self::Owner,
        }
    }
}

#[derive(Debug, serde::Serialize, utoipa::ToSchema)]
pub(super) struct UserProfile {
    user_id: uuid::Uuid,
    kind: UserKind,
    role: UserRole,
    display_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    email: Option<String>,
    email_verified: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    avatar_url: Option<String>,
}

impl From<canopy_services::user::UserProfile> for UserProfile {
    fn from(value: canopy_services::user::UserProfile) -> Self {
        Self {
            user_id: value.user_id.into(),
            kind: value.kind.into(),
            role: value.role.into(),
            display_name: value.display_name,
            email: value.email,
            email_verified: value.email_verified,
            avatar_url: value.avatar_url,
        }
    }
}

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
        (status = 200, description = "User profile", body = UserProfile),
        (status = 401, description = "Authentication required", body = ErrorResponse),
        (status = 403, description = "Access denied", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse),
    )
)]
async fn me(
    principal: ApiPrincipal<ApiRead>,
    Extension(users): Extension<Arc<UserService>>,
) -> Result<Json<UserProfile>, ApiError> {
    let profile = users.get_profile(&principal).await?;

    Ok(Json(profile.into()))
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

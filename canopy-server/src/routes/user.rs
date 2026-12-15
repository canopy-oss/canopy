use super::{ApiError, extractors::session::AuthenticatedSession, no_store};
use axum::{Extension, Json, Router, http::StatusCode, routing::get};
use canopy_protocol::api::{CurrentUserResponse, Role};
use canopy_services::user::{PublicUserProfile, UserRole, UserService, UserServiceError};
use std::sync::Arc;

pub fn router() -> Router {
    no_store(Router::new().route("/api/user/me", get(me)))
}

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

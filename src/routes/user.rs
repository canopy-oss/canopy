use dioxus::prelude::*;

#[cfg(feature = "server")]
use {
    super::extractors::session::AuthenticatedSession,
    axum::{
        Extension,
        http::{HeaderValue, header},
    },
    canopy_services::user::{PublicUserProfile, UserService},
    std::sync::Arc,
};

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CurrentUserResponse {
    pub user_id: String,
    pub display_name: String,
    pub email: String,
    pub email_verified: bool,
    pub avatar_url: Option<String>,
}

#[cfg(feature = "server")]
impl From<PublicUserProfile> for CurrentUserResponse {
    fn from(profile: PublicUserProfile) -> Self {
        Self {
            user_id: profile.user_id.to_string(),
            display_name: profile.display_name,
            email: profile.email,
            email_verified: profile.email_verified,
            avatar_url: profile.avatar_url,
        }
    }
}

#[get("/api/user/me", session: AuthenticatedSession, users: Extension<Arc<UserService>>)]
pub async fn me() -> Result<CurrentUserResponse, HttpError> {
    if let Some(context) = FullstackContext::current() {
        context.add_response_header(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }

    let profile = users
        .get_public_profile(session.tenant_id(), session.user_id())
        .await
        .map_err(errors::convert_user_error)?;

    Ok(profile.into())
}

#[cfg(feature = "server")]
mod errors {
    use axum::http::StatusCode;
    use canopy_services::user::UserServiceError;
    use dioxus::fullstack::HttpError;

    pub(super) fn convert_user_error(error: UserServiceError) -> HttpError {
        let (status, message) = match error {
            UserServiceError::NotFound => (StatusCode::UNAUTHORIZED, "Authentication is required"),
            UserServiceError::InactiveUser => (StatusCode::FORBIDDEN, "User is inactive"),
            UserServiceError::Repository(_) => (StatusCode::INTERNAL_SERVER_ERROR, ""),
        };

        HttpError::new(status, message)
    }
}

#[cfg(all(test, feature = "server"))]
mod tests;

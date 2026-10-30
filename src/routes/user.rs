use dioxus::prelude::*;

#[cfg(feature = "server")]
use {
    self::http::UserHttpError,
    super::session::AuthenticatedSession,
    axum::{
        Extension,
        http::{HeaderValue, header},
    },
    canopy_services::user::UserService,
    std::sync::Arc,
};

#[cfg(feature = "server")]
mod http;

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CurrentUserResponse {
    pub user_id: String,
    pub display_name: String,
    pub email: String,
    pub email_verified: bool,
    pub avatar_url: Option<String>,
}

#[get("/api/user/me", session: AuthenticatedSession, users: Extension<Arc<UserService>>)]
pub async fn me() -> Result<CurrentUserResponse, HttpError> {
    if let Some(context) = FullstackContext::current() {
        context.add_response_header(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }

    let profile = users
        .get_public_profile(session.tenant_id(), session.user_id())
        .await
        .map_err(UserHttpError::from)?;

    Ok(profile.into())
}

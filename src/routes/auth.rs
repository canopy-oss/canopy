use dioxus::prelude::*;

#[cfg(feature = "server")]
use {
    self::http::{AuthHttpError, LoginHttpResponse},
    axum::{
        Extension,
        http::{HeaderValue, header},
    },
    canopy_services::auth::AuthService,
    std::sync::Arc,
};

#[cfg(feature = "server")]
mod http;

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LoginResponse {
    pub authorization_url: String,
    /// RFC 3339 timestamp for the pending login's expiry.
    pub expires_at: String,
}

/// Start login, then navigate the browser to the returned authorization URL.
/// Dioxus serializes HttpError as JSON containing `code` and `message`.
#[post("/api/auth/{tenant_id}/login", auth: Extension<Arc<AuthService>>)]
pub async fn login_tenant(tenant_id: String) -> Result<LoginResponse, HttpError> {
    let context = FullstackContext::current().ok_or_else(AuthHttpError::unavailable)?;
    context.add_response_header(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));

    let tenant_id = tenant_id.parse().map_err(AuthHttpError::from)?;

    let login = auth
        .login_tenant(tenant_id)
        .await
        .map_err(AuthHttpError::from)?;

    let response = LoginHttpResponse::try_from(login)?;
    context.add_response_header(header::SET_COOKIE, response.cookie);

    Ok(response.body)
}

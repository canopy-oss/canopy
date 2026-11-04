use dioxus::fullstack::response::Response;
use dioxus::prelude::*;

#[cfg(feature = "server")]
use {
    self::http::{
        AuthHttpError, CallbackHttpRequest, CallbackHttpResponse, CallbackQuery, LoginHttpResponse,
    },
    axum::{
        Extension,
        extract::Query,
        http::{HeaderValue, header},
    },
    axum_extra::extract::cookie::CookieJar,
    canopy_services::auth::AuthService,
    std::sync::Arc,
};

#[cfg(feature = "server")]
pub(super) mod http;

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LoginResponse {
    pub authorization_url: String,
    /// RFC 3339 timestamp for the pending login's expiry.
    pub expires_at: String,
}

/// Provider redirect endpoint. Tenant selection and all callback values are untrusted input.
#[get("/api/auth/callback", auth: Extension<Arc<AuthService>>, query: Query<CallbackQuery>, cookies: CookieJar)]
pub async fn oidc_callback() -> Result<Response, HttpError> {
    let context = FullstackContext::current().ok_or_else(AuthHttpError::unavailable)?;

    context.add_response_header(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));

    context.add_response_header(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );

    let request = CallbackHttpRequest::try_from((query.0, cookies))?;

    let session = auth
        .callback_tenant(request.tenant_id, request.callback)
        .await
        .map_err(AuthHttpError::from)?;

    let response = CallbackHttpResponse::try_from(session)?;

    Ok(response.0)
}

/// Start login, then navigate the browser to the returned authorization URL.
/// Dioxus serializes HttpError as JSON containing `code` and `message`.
#[post("/api/auth/login?tenant_slug", auth: Extension<Arc<AuthService>>)]
pub async fn login_tenant(tenant_slug: String) -> Result<LoginResponse, HttpError> {
    let context = FullstackContext::current().ok_or_else(AuthHttpError::unavailable)?;
    context.add_response_header(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));

    let login = auth
        .login_tenant(&tenant_slug)
        .await
        .map_err(AuthHttpError::from)?;

    let response = LoginHttpResponse::try_from(login)?;
    context.add_response_header(header::SET_COOKIE, response.cookie);

    Ok(response.body)
}

use dioxus::fullstack::response::Response;
use dioxus::prelude::*;

#[cfg(feature = "server")]
use {
    self::cookies::AuthCookies,
    self::http::{
        AuthHttpError, CallbackHttpRequest, CallbackHttpResponse, CallbackQuery, LoginHttpResponse,
    },
    axum::{
        Extension,
        extract::Query,
        http::{HeaderValue, header},
    },
    axum_extra::extract::cookie::CookieJar,
    canopy_services::authn::AuthenticationService,
    std::sync::Arc,
};

#[cfg(feature = "server")]
pub(super) mod http;

#[cfg(feature = "server")]
pub(crate) mod cookies;

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LoginResponse {
    pub authorization_url: String,
    /// RFC 3339 timestamp for the pending login's expiry.
    pub expires_at: String,
}

/// Provider redirect endpoint. Tenant selection and all callback values are untrusted input.
#[get("/api/auth/callback", auth: Extension<Arc<AuthenticationService>>, query: Query<CallbackQuery>, cookies: CookieJar, policy: Extension<AuthCookies>)]
pub async fn oidc_callback() -> Result<Response, HttpError> {
    let context = FullstackContext::current().ok_or_else(AuthHttpError::unavailable)?;

    context.add_response_header(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));

    context.add_response_header(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );

    let request = CallbackHttpRequest::try_from((query.0, cookies, policy.0))?;

    let session = auth
        .callback_tenant(request.tenant_id, request.callback)
        .await
        .map_err(AuthHttpError::from)?;

    let response = CallbackHttpResponse::try_from((session, policy.0))?;

    Ok(response.0)
}

/// Start login, then navigate the browser to the returned authorization URL.
/// Dioxus serializes HttpError as JSON containing `code` and `message`.
#[post("/api/auth/login?tenant_slug&return_path", auth: Extension<Arc<AuthenticationService>>, policy: Extension<AuthCookies>)]
pub async fn login_tenant(
    tenant_slug: String,
    return_path: Option<String>,
) -> Result<LoginResponse, HttpError> {
    let context = FullstackContext::current().ok_or_else(AuthHttpError::unavailable)?;
    context.add_response_header(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));

    let login = auth
        .login_tenant_with_return_path(&tenant_slug, return_path.as_deref())
        .await
        .map_err(AuthHttpError::from)?;

    let response = LoginHttpResponse::try_from((login, policy.0))?;
    context.add_response_header(header::SET_COOKIE, response.cookie);

    Ok(response.body)
}

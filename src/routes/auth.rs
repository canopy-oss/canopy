use axum::{
    Extension, Json, Router,
    extract::Query,
    http::{HeaderValue, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use axum_extra::extract::cookie::CookieJar;
use canopy_protocol::api::LoginResponse;
use canopy_services::authn::AuthenticationService;
use std::sync::Arc;
use tower_http::set_header::SetResponseHeaderLayer;

use self::cookies::AuthCookies;
use self::http::{CallbackHttpRequest, CallbackHttpResponse, CallbackQuery, LoginHttpResponse};
use super::{
    ApiError,
    extractors::origin::{RequestOrigins, VerifiedOrigin},
    no_store,
};

pub(crate) mod cookies;
mod http;

#[derive(serde::Deserialize)]
struct LoginQuery {
    tenant_slug: String,
    return_path: Option<String>,
}

pub fn router(origins: RequestOrigins) -> Router {
    let callback = get(oidc_callback).layer(SetResponseHeaderLayer::overriding(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    ));

    no_store(
        Router::new()
            .route("/api/auth/callback", callback)
            .route("/api/auth/login", post(login_tenant))
            .with_state(origins),
    )
}

async fn oidc_callback(
    Extension(auth): Extension<Arc<AuthenticationService>>,
    Query(query): Query<CallbackQuery>,
    cookies: CookieJar,
    Extension(policy): Extension<AuthCookies>,
) -> Result<Response, ApiError> {
    let request = CallbackHttpRequest::try_from((query, cookies, policy))?;

    let session = auth
        .callback_tenant(request.tenant_id, request.callback)
        .await?;

    let response = CallbackHttpResponse::try_from((session, policy))?;

    Ok(response.0)
}

async fn login_tenant(
    _: VerifiedOrigin,
    Extension(auth): Extension<Arc<AuthenticationService>>,
    Extension(policy): Extension<AuthCookies>,
    Query(query): Query<LoginQuery>,
) -> Result<impl IntoResponse, ApiError> {
    let login = auth
        .login_tenant_with_return_path(&query.tenant_slug, query.return_path.as_deref())
        .await?;

    let response = LoginHttpResponse::try_from((login, policy))?;

    Ok(([(header::SET_COOKIE, response.cookie)], Json(response.body)))
}

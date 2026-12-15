use axum::{
    Extension, Json,
    extract::Query,
    http::{HeaderValue, header},
    response::{IntoResponse, Response},
    routing::get,
};
use axum_extra::extract::{WithRejection, cookie::CookieJar};
use canopy_services::authn::AuthenticationService;
use std::sync::Arc;
use tower_http::set_header::SetResponseHeaderLayer;
use utoipa_axum::{router::OpenApiRouter, routes};

use self::cookies::AuthCookies;
use self::http::{CallbackHttpRequest, CallbackHttpResponse, CallbackQuery, LoginHttpResponse};
use super::{
    ApiError, ErrorResponse,
    extractors::origin::{RequestOrigins, VerifiedOrigin},
    no_store,
};

pub(crate) mod cookies;
mod http;

#[derive(Debug, serde::Serialize, utoipa::ToSchema)]
struct LoginResponse {
    authorization_url: String,
    /// RFC 3339 timestamp for the pending login's expiry.
    #[schema(format = "date-time")]
    expires_at: String,
}

impl From<canopy_services::authn::TenantLogin> for LoginResponse {
    fn from(value: canopy_services::authn::TenantLogin) -> Self {
        Self {
            authorization_url: value.authorization_url.into(),
            expires_at: value.expires_at.to_rfc3339(),
        }
    }
}

#[derive(serde::Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
struct LoginQuery {
    tenant_slug: String,
    return_path: Option<String>,
}

pub fn router<S>() -> OpenApiRouter<S>
where
    S: Clone + Send + Sync + 'static,
    RequestOrigins: axum::extract::FromRef<S>,
{
    let callback = get(oidc_callback).layer(SetResponseHeaderLayer::overriding(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    ));

    no_store(
        OpenApiRouter::default()
            .route("/api/auth/callback", callback)
            .routes(routes!(login_tenant)),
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

/// Start tenant sign-in and set the browser binding cookie.
#[utoipa::path(
    post,
    path = "/api/auth/login",
    tag = "auth",
    operation_id = "login_tenant",
    params(LoginQuery),
    responses(
        (status = 200, description = "Identity provider redirect URL and expiration", body = LoginResponse,
            headers(("Set-Cookie" = String, description = "Set the login binding cookie"))),
        (status = 400, description = "Invalid tenant or return path", body = ErrorResponse),
        (status = 403, description = "Access denied", body = ErrorResponse),
        (status = 404, description = "Tenant not found", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse),
        (status = 502, description = "Identity provider unavailable", body = ErrorResponse),
    )
)]
async fn login_tenant(
    _: VerifiedOrigin,
    Extension(auth): Extension<Arc<AuthenticationService>>,
    Extension(policy): Extension<AuthCookies>,
    WithRejection(Query(query), _): WithRejection<Query<LoginQuery>, ApiError>,
) -> Result<impl IntoResponse, ApiError> {
    let login = auth
        .login_tenant_with_return_path(&query.tenant_slug, query.return_path.as_deref())
        .await?;

    let response = LoginHttpResponse::try_from((login, policy))?;

    Ok(([(header::SET_COOKIE, response.cookie)], Json(response.body)))
}

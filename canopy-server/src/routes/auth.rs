use axum::{
    Extension, Json,
    extract::Query,
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use axum_extra::extract::{WithRejection, cookie::CookieJar};
use canopy_services::authn::{
    AuthenticationService, CallbackOutcome,
    oauth::{CanopyOAuthSubject, OAuthConsentService},
};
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
pub(crate) mod http;

#[derive(Debug, serde::Serialize, utoipa::ToSchema)]
pub(crate) struct LoginResponse {
    pub authorization_url: String,
    /// RFC 3339 timestamp for the pending login's expiry.
    #[schema(format = "date-time")]
    pub expires_at: String,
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
            .routes(routes!(login_tenant))
            .routes(routes!(logout))
            .routes(routes!(logout_everywhere)),
    )
}

/// End the current browser session.
#[utoipa::path(
    post,
    path = "/api/auth/logout",
    tag = "auth",
    operation_id = "logout",
    security(("session" = [])),
    responses(
        (status = 204, description = "Session revoked"),
        (status = 401, description = "Authentication required", body = ErrorResponse),
        (status = 403, description = "Invalid origin", body = ErrorResponse),
        (status = 500, description = "Session unavailable", body = ErrorResponse),
    )
)]
async fn logout(
    _: VerifiedOrigin,
    session: super::extractors::session::AuthenticatedSession,
    Extension(scoped): Extension<super::extractors::session::ScopedTenantSlug>,
    Extension(sessions): Extension<Arc<canopy_services::authn::SessionService>>,
    Extension(policy): Extension<AuthCookies>,
) -> Result<impl IntoResponse, ApiError> {
    sessions.revoke(session.id()).await?;

    Ok(clear_session(policy, &scoped.0))
}

/// Revoke all sessions and application grants for the signed-in account.
#[utoipa::path(
    post,
    path = "/api/auth/logout-everywhere",
    tag = "auth",
    operation_id = "logout_everywhere",
    security(("session" = [])),
    responses(
        (status = 204, description = "Session revoked"),
        (status = 401, description = "Authentication required", body = ErrorResponse),
        (status = 403, description = "Invalid origin", body = ErrorResponse),
        (status = 500, description = "Session unavailable", body = ErrorResponse),
    )
)]
async fn logout_everywhere(
    Extension(oauth): Extension<Arc<canopy_services::authn::oauth::OAuthConsentService>>,
    _: VerifiedOrigin,
    session: super::extractors::session::AuthenticatedSession,
    Extension(scoped): Extension<super::extractors::session::ScopedTenantSlug>,
    Extension(sessions): Extension<Arc<canopy_services::authn::SessionService>>,
    Extension(policy): Extension<AuthCookies>,
) -> Result<impl IntoResponse, ApiError> {
    sessions
        .logout_everywhere(session.session(), &oauth)
        .await?;

    Ok(clear_session(policy, &scoped.0))
}

fn clear_session(policy: AuthCookies, tenant_slug: &str) -> impl IntoResponse + use<> {
    let secure = if policy.secure() { "; Secure" } else { "" };
    let name = policy.session_name();
    let path = AuthCookies::tenant_session_path(tenant_slug);

    (
        StatusCode::NO_CONTENT,
        [(
            header::SET_COOKIE,
            format!("{name}=; Path={path}; Max-Age=0; HttpOnly; SameSite=Lax{secure}"),
        )],
    )
}

async fn oidc_callback(
    Extension(auth): Extension<Arc<AuthenticationService>>,
    Extension(oauth): Extension<Arc<OAuthConsentService>>,
    Query(query): Query<CallbackQuery>,
    cookies: CookieJar,
    Extension(policy): Extension<AuthCookies>,
) -> Result<Response, ApiError> {
    let request = CallbackHttpRequest::try_from((query, &cookies, policy))?;

    match auth
        .callback_tenant(request.tenant_id, request.callback)
        .await?
    {
        CallbackOutcome::WebSession(session) => {
            let response = CallbackHttpResponse::try_from((session, policy))?;

            Ok(response.0)
        }
        CallbackOutcome::OAuthLogin(oauth_login) => {
            let cookie_name = policy.oauth_name(&oauth_login.oauth_transaction_id.to_string());

            let browser_binding = cookies
                .get(&cookie_name)
                .map(|cookie| cookie.value())
                .ok_or_else(|| {
                    ApiError::new(
                        StatusCode::BAD_REQUEST,
                        "Missing authorization session cookie",
                    )
                })?;

            let subject = CanopyOAuthSubject::new(oauth_login.tenant_id, oauth_login.user_id);

            let completion = oauth
                .complete_oauth_login(oauth_login.oauth_transaction_id, browser_binding, subject)
                .await?;

            let response = CallbackHttpResponse::oauth_completion(
                &oauth_login.state,
                oauth_login.oauth_transaction_id,
                completion,
                policy,
            )?;

            Ok(response.0)
        }
    }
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

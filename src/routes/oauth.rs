use dioxus::prelude::*;
use serde::{Deserialize, Serialize};

#[cfg(feature = "server")]
use {
    crate::routes::{auth::cookies::AuthCookies, extractors::session::AuthenticatedSession},
    axum::{
        Extension, Json, Router,
        extract::{Query, Request, State},
        http::{HeaderValue, StatusCode, header},
        response::{IntoResponse, Redirect, Response},
        routing::{get, post},
    },
    axum_extra::extract::cookie::{Cookie, CookieJar, SameSite},
    canopy_services::oauth::{
        AuthorizationRequest, AuthorizationServer, CanopyOAuthSubject, ConsentDetails,
        OAuthConsentError, OAuthConsentService, Storage,
    },
    oauth_as::{AuthorizationService, ServiceBuilder, SystemClock},
    std::sync::Arc,
    time::OffsetDateTime,
    uuid::Uuid,
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConsentDetailsResponse {
    pub transaction_id: String,
    pub client_id: String,
    pub client_name: String,
    pub client_host: String,
    pub redirect_host: String,
    pub redirect_is_loopback: bool,
    pub resource: String,
    pub scopes: Vec<String>,
    pub tenant_slug: String,
    pub user_display_name: String,
    pub user_email: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConsentDecisionResponse {
    pub redirect_url: Option<String>,
}

#[cfg(feature = "server")]
impl From<ConsentDetails> for ConsentDetailsResponse {
    fn from(value: ConsentDetails) -> Self {
        Self {
            transaction_id: value.transaction_id.to_string(),
            client_id: value.client_id,
            client_name: value.client_name,
            client_host: value.client_host,
            redirect_host: value.redirect_host,
            redirect_is_loopback: value.redirect_is_loopback,
            resource: value.resource,
            scopes: value.scopes,
            tenant_slug: value.tenant_slug,
            user_display_name: value.user_display_name,
            user_email: value.user_email,
        }
    }
}

/// Fetches consent details for a pending OAuth authorization transaction and binds
/// the pending request to the currently signed-in account and session.
#[get("/api/oauth/consent?txn", session: AuthenticatedSession, oauth: Extension<Arc<OAuthConsentService>>, cookies: CookieJar, policy: Extension<AuthCookies>)]
pub async fn get_oauth_consent(txn: String) -> Result<ConsentDetailsResponse, HttpError> {
    if let Some(context) = FullstackContext::current() {
        context.add_response_header(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }

    let txn_id = txn
        .parse::<Uuid>()
        .map_err(|_| HttpError::new(StatusCode::BAD_REQUEST, "Invalid authorization request"))?;

    let browser_binding = cookies
        .get(&policy.oauth_name(&txn))
        .map(|cookie| cookie.value())
        .ok_or_else(|| {
            HttpError::new(
                StatusCode::BAD_REQUEST,
                "Missing authorization session cookie",
            )
        })?;

    let details = oauth
        .get_consent_details(
            txn_id,
            browser_binding,
            CanopyOAuthSubject::new(session.tenant_id(), session.user_id()),
            session.token_id(),
        )
        .await
        .map_err(convert_consent_error)?;

    Ok(details.into())
}

/// Approves or denies a pending OAuth authorization transaction.
#[post("/api/oauth/consent/decision", session: AuthenticatedSession, oauth: Extension<Arc<OAuthConsentService>>, cookies: CookieJar, policy: Extension<AuthCookies>)]
pub async fn submit_oauth_consent(
    txn: String,
    approved: bool,
) -> Result<ConsentDecisionResponse, HttpError> {
    let context = FullstackContext::current()
        .ok_or_else(|| HttpError::new(StatusCode::INTERNAL_SERVER_ERROR, "Unavailable"))?;

    context.add_response_header(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));

    let txn_id = txn
        .parse::<Uuid>()
        .map_err(|_| HttpError::new(StatusCode::BAD_REQUEST, "Invalid authorization request"))?;

    let cookie_name = policy.oauth_name(&txn);

    let browser_binding = cookies
        .get(&cookie_name)
        .map(|cookie| cookie.value())
        .ok_or_else(|| {
            HttpError::new(
                StatusCode::BAD_REQUEST,
                "Missing authorization session cookie",
            )
        })?;

    let redirect_url = if approved {
        let redirect = oauth
            .approve_authorization(
                txn_id,
                browser_binding,
                CanopyOAuthSubject::new(session.tenant_id(), session.user_id()),
                session.token_id(),
            )
            .await
            .map_err(convert_consent_error)?;

        Some(redirect.location)
    } else {
        oauth
            .deny_authorization(txn_id, browser_binding)
            .await
            .map_err(convert_consent_error)?;

        None
    };

    let clear_cookie = Cookie::build((cookie_name, ""))
        .http_only(true)
        .secure(policy.secure())
        .same_site(SameSite::Lax)
        .path("/")
        .expires(OffsetDateTime::UNIX_EPOCH)
        .max_age(time::Duration::ZERO)
        .build();

    if let Ok(header_value) = HeaderValue::from_str(&clear_cookie.to_string()) {
        context.add_response_header(header::SET_COOKIE, header_value);
    }

    Ok(ConsentDecisionResponse { redirect_url })
}

#[cfg(feature = "server")]
fn convert_consent_error(error: OAuthConsentError) -> HttpError {
    let (status, message) = match error {
        OAuthConsentError::InvalidTransaction => (
            StatusCode::BAD_REQUEST,
            "Authorization request is invalid or expired",
        ),
        OAuthConsentError::SessionChanged => (
            StatusCode::CONFLICT,
            "Your signed-in session changed; reload the page to review consent again",
        ),
        OAuthConsentError::AccountUnavailable => (StatusCode::FORBIDDEN, "Account is not active"),
        _ => (
            StatusCode::INTERNAL_SERVER_ERROR,
            "Unable to process authorization request",
        ),
    };

    HttpError::new(status, message)
}

#[cfg(feature = "server")]
const MAX_CONCURRENT_AUTHORIZATIONS: usize = 32;

/// Mounts the canonical `oauth-as` HTTP endpoints (`/.well-known/oauth-authorization-server`,
/// `/token`, `/revoke`) alongside Canopy's browser-bound `/authorize` handoff.
#[cfg(feature = "server")]
pub fn router<S: Storage + Send + Sync + 'static>(
    server: Arc<AuthorizationServer<S>>,
    consent: Arc<OAuthConsentService>,
) -> Router {
    let service = ServiceBuilder::new(server)
        .build()
        .expect("valid oauth-as server configuration");

    let protocol_routes = Router::new()
        .route(oauth_as::WELL_KNOWN_PATH, get(handle_oauth_as::<S>))
        .route("/token", post(handle_oauth_as::<S>))
        .route("/revoke", post(handle_oauth_as::<S>))
        .with_state(service);

    Router::new()
        .route(
            "/authorize",
            get(authorize).layer(tower::limit::ConcurrencyLimitLayer::new(
                MAX_CONCURRENT_AUTHORIZATIONS,
            )),
        )
        .with_state(consent)
        .merge(protocol_routes)
}

#[cfg(feature = "server")]
async fn handle_oauth_as<S: Storage + Send + Sync + 'static>(
    State(service): State<AuthorizationService<S, SystemClock>>,
    request: Request,
) -> Response {
    match tokio::spawn(async move { service.handle(request).await }).await {
        Ok(response) => response.map(|body| axum::body::Body::from(body.into_bytes())),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

#[cfg(feature = "server")]
async fn authorize(
    State(oauth): State<Arc<OAuthConsentService>>,
    Extension(policy): Extension<AuthCookies>,
    Query(params): Query<Vec<(String, String)>>,
) -> Response {
    let request = AuthorizationRequest::from_pairs(params);

    let started = match oauth.start_authorization(request).await {
        Ok(started) => started,
        Err(OAuthConsentError::AuthorizationRedirectError { location }) => {
            let mut response = Redirect::to(&location).into_response();
            response
                .headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));

            return response;
        }
        Err(error) => return authorize_error_response(error),
    };

    let Ok(expiry) = OffsetDateTime::from_unix_timestamp(started.expires_at.timestamp()) else {
        return authorize_error_response(OAuthConsentError::Internal(anyhow::anyhow!(
            "invalid pending authorization expiry"
        )));
    };

    let txn = started.transaction_id.to_string();

    let cookie = Cookie::build((policy.oauth_name(&txn), started.browser_binding))
        .http_only(true)
        .secure(policy.secure())
        .same_site(SameSite::Lax)
        .path("/")
        .expires(expiry)
        .build();

    let Ok(cookie_header) = HeaderValue::from_str(&cookie.to_string()) else {
        return authorize_error_response(OAuthConsentError::Internal(anyhow::anyhow!(
            "invalid authorization cookie header"
        )));
    };

    let mut response = Redirect::to(&format!("/oauth/consent?txn={txn}")).into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
        .headers_mut()
        .append(header::SET_COOKIE, cookie_header);

    response
}

#[cfg(feature = "server")]
fn authorize_error_response(error: OAuthConsentError) -> Response {
    let mut response = match error {
        OAuthConsentError::Direct(body) => {
            let status =
                StatusCode::from_u16(body.http_status()).unwrap_or(StatusCode::BAD_REQUEST);

            (status, Json(body)).into_response()
        }
        OAuthConsentError::InvalidClientId
        | OAuthConsentError::ClientMetadataFetchFailed
        | OAuthConsentError::InvalidClientMetadata => (
            StatusCode::BAD_REQUEST,
            Json(
                oauth_as::ErrorResponse::new(oauth_as::ErrorCode::InvalidClient)
                    .with_description("Invalid or unreachable client_id metadata document"),
            ),
        )
            .into_response(),
        other => {
            tracing::error!(%other, "OAuth authorization error");

            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(oauth_as::ErrorResponse::new(
                    oauth_as::ErrorCode::ServerError,
                )),
            )
                .into_response()
        }
    };

    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));

    response
}

#[cfg(all(test, feature = "server"))]
mod tests;

use dioxus::prelude::*;
use serde::{Deserialize, Serialize};

#[cfg(feature = "server")]
mod metadata;

#[cfg(feature = "server")]
use {
    self::metadata::{AuthorizationServerMetadata, TokenResponseBody},
    crate::routes::{auth::cookies::AuthCookies, extractors::session::AuthenticatedSession},
    axum::{
        Extension, Form, Json, Router,
        extract::{Query, State, rejection::FormRejection},
        http::{HeaderValue, StatusCode, header},
        response::{IntoResponse, Redirect, Response},
        routing::{get, post},
    },
    axum_extra::extract::cookie::{Cookie, CookieJar, SameSite},
    canopy_services::oauth::{
        AuthorizationCode, AuthorizationRequest, ClientId, CodeTokenRequest, ConsentDetails,
        OAuthAuthorizationService, OAuthError, RefreshToken, RefreshTokenRequest,
    },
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
#[get("/api/oauth/consent?txn", session: AuthenticatedSession, oauth: Extension<Arc<OAuthAuthorizationService>>, cookies: CookieJar, policy: Extension<AuthCookies>)]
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
            session.tenant_id(),
            session.user_id(),
            session.token_id(),
        )
        .await
        .map_err(convert_consent_error)?;

    Ok(details.into())
}

/// Approves or denies a pending OAuth authorization transaction.
#[post("/api/oauth/consent/decision", session: AuthenticatedSession, oauth: Extension<Arc<OAuthAuthorizationService>>, cookies: CookieJar, policy: Extension<AuthCookies>)]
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
                session.tenant_id(),
                session.user_id(),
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
fn convert_consent_error(error: OAuthError) -> HttpError {
    let (status, message) = match error {
        OAuthError::InvalidTransaction => (
            StatusCode::BAD_REQUEST,
            "Authorization request is invalid or expired",
        ),
        OAuthError::SessionChanged => (
            StatusCode::CONFLICT,
            "Your signed-in session changed; reload the page to review consent again",
        ),
        OAuthError::AccountUnavailable => (StatusCode::FORBIDDEN, "Account is not active"),
        _ => (
            StatusCode::INTERNAL_SERVER_ERROR,
            "Unable to process authorization request",
        ),
    };

    HttpError::new(status, message)
}

#[cfg(feature = "server")]
const MAX_CONCURRENT_AUTHORIZATIONS: usize = 32;

#[cfg(feature = "server")]
pub fn router(oauth: Arc<OAuthAuthorizationService>) -> Router {
    Router::new()
        .route(
            "/.well-known/oauth-authorization-server",
            get(authorization_server_metadata),
        )
        .route(
            "/oauth/authorize",
            get(authorize).layer(tower::limit::ConcurrencyLimitLayer::new(
                MAX_CONCURRENT_AUTHORIZATIONS,
            )),
        )
        .route("/oauth/token", post(token))
        .route("/oauth/revoke", post(revoke))
        .with_state(oauth)
}

#[cfg(feature = "server")]
async fn authorization_server_metadata(
    State(oauth): State<Arc<OAuthAuthorizationService>>,
) -> impl IntoResponse {
    Json(AuthorizationServerMetadata::from(oauth.config()))
}

#[cfg(feature = "server")]
#[derive(Deserialize)]
struct AuthorizeQuery {
    response_type: Option<String>,
    client_id: Option<String>,
    redirect_uri: Option<String>,
    scope: Option<String>,
    state: Option<String>,
    code_challenge: Option<String>,
    code_challenge_method: Option<String>,
    resource: Option<String>,
}

#[cfg(feature = "server")]
async fn authorize(
    State(oauth): State<Arc<OAuthAuthorizationService>>,
    Extension(policy): Extension<AuthCookies>,
    Query(query): Query<AuthorizeQuery>,
) -> Response {
    let request = AuthorizationRequest {
        response_type: query.response_type.unwrap_or_default(),
        client_id: query.client_id.unwrap_or_default(),
        redirect_uri: query.redirect_uri.unwrap_or_default(),
        scope: query.scope,
        state: query.state,
        code_challenge: query.code_challenge.unwrap_or_default(),
        code_challenge_method: query.code_challenge_method.unwrap_or_default(),
        resource: query.resource,
    };

    let started = match oauth.start_authorization(request).await {
        Ok(started) => started,
        Err(OAuthError::AuthorizationRedirectError { location }) => {
            let mut response = Redirect::to(&location).into_response();
            response
                .headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));

            return response;
        }
        Err(error) => return oauth_error_response(error),
    };

    let Ok(expiry) = OffsetDateTime::from_unix_timestamp(started.expires_at.timestamp()) else {
        return oauth_error_response(OAuthError::InvalidConfiguration);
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
        return oauth_error_response(OAuthError::InvalidConfiguration);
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
#[derive(Deserialize)]
struct TokenForm {
    grant_type: Option<String>,
    code: Option<String>,
    redirect_uri: Option<String>,
    client_id: Option<String>,
    code_verifier: Option<String>,
    refresh_token: Option<String>,
    scope: Option<String>,
    resource: Option<String>,
}

#[cfg(feature = "server")]
enum TokenGrant {
    AuthorizationCode(CodeTokenRequest),
    RefreshToken(RefreshTokenRequest),
}

#[cfg(feature = "server")]
impl TryFrom<TokenForm> for TokenGrant {
    type Error = (&'static str, &'static str);

    fn try_from(form: TokenForm) -> Result<Self, Self::Error> {
        let Some(grant_type) = form.grant_type.as_deref() else {
            return Err(("invalid_request", "grant_type is required"));
        };

        match grant_type {
            "authorization_code" => Ok(Self::AuthorizationCode(CodeTokenRequest {
                code: AuthorizationCode::new(form.code.unwrap_or_default()),
                redirect_uri: form.redirect_uri,
                client_id: ClientId::new(form.client_id.unwrap_or_default()),
                code_verifier: form.code_verifier.unwrap_or_default(),
                resource: form.resource,
            })),
            "refresh_token" => Ok(Self::RefreshToken(RefreshTokenRequest {
                refresh_token: RefreshToken::new(form.refresh_token.unwrap_or_default()),
                client_id: ClientId::new(form.client_id.unwrap_or_default()),
                scope: form.scope,
                resource: form.resource,
            })),
            _ => Err(("unsupported_grant_type", "Unsupported grant_type")),
        }
    }
}

#[cfg(feature = "server")]
async fn token(
    State(oauth): State<Arc<OAuthAuthorizationService>>,
    form: Result<Form<TokenForm>, FormRejection>,
) -> Response {
    let Ok(Form(form)) = form else {
        return oauth_json_error(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "Malformed token request body",
        );
    };

    let grant = match TokenGrant::try_from(form) {
        Ok(grant) => grant,
        Err((code, description)) => {
            return oauth_json_error(StatusCode::BAD_REQUEST, code, description);
        }
    };

    let result = match grant {
        TokenGrant::AuthorizationCode(request) => oauth.exchange_authorization_code(request).await,
        TokenGrant::RefreshToken(request) => oauth.refresh_access_token(request).await,
    };

    match result {
        Ok(tokens) => {
            let mut response =
                (StatusCode::OK, Json(TokenResponseBody::from(tokens))).into_response();
            response
                .headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            response
                .headers_mut()
                .insert(header::PRAGMA, HeaderValue::from_static("no-cache"));

            response
        }
        Err(error) => oauth_error_response(error),
    }
}

#[cfg(feature = "server")]
#[derive(Deserialize)]
struct RevokeForm {
    token: Option<String>,
    client_id: Option<String>,
}

#[cfg(feature = "server")]
async fn revoke(
    State(oauth): State<Arc<OAuthAuthorizationService>>,
    form: Result<Form<RevokeForm>, FormRejection>,
) -> Response {
    let Ok(Form(form)) = form else {
        return oauth_json_error(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "Malformed revocation request body",
        );
    };

    let token = form.token.as_deref().unwrap_or_default();

    if let Err(error) = oauth.revoke_token(token, form.client_id.as_deref()).await {
        return oauth_error_response(error);
    }

    let mut response = StatusCode::OK.into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));

    response
}

#[cfg(feature = "server")]
fn oauth_error_response(error: OAuthError) -> Response {
    let (status, code, description) = match error {
        OAuthError::InvalidRequest(msg) => (StatusCode::BAD_REQUEST, "invalid_request", msg),
        OAuthError::InvalidClientId
        | OAuthError::ClientMetadataFetchFailed
        | OAuthError::InvalidClientMetadata => (
            StatusCode::BAD_REQUEST,
            "invalid_client",
            "Invalid or unreachable client_id metadata document",
        ),
        OAuthError::InvalidRedirectUri => (
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "Invalid redirect_uri",
        ),
        OAuthError::InvalidScope => (
            StatusCode::BAD_REQUEST,
            "invalid_scope",
            "Requested scope is not supported",
        ),
        OAuthError::InvalidResource => (
            StatusCode::BAD_REQUEST,
            "invalid_target",
            "Requested resource is not supported",
        ),
        OAuthError::InvalidGrant
        | OAuthError::InvalidTransaction
        | OAuthError::SessionChanged
        | OAuthError::AccountUnavailable => (
            StatusCode::BAD_REQUEST,
            "invalid_grant",
            "Authorization grant is invalid or expired",
        ),
        OAuthError::InvalidToken => (
            StatusCode::UNAUTHORIZED,
            "invalid_token",
            "Access token is invalid or expired",
        ),
        OAuthError::InsufficientScope => (
            StatusCode::FORBIDDEN,
            "insufficient_scope",
            "Access token lacks required scope",
        ),
        OAuthError::AuthorizationRedirectError { .. }
        | OAuthError::InvalidConfiguration
        | OAuthError::Internal(_) => {
            tracing::error!(%error, "OAuth server error");

            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "server_error",
                "Internal authorization server error",
            )
        }
    };

    oauth_json_error(status, code, description)
}

#[cfg(feature = "server")]
fn oauth_json_error(status: StatusCode, error: &str, description: &str) -> Response {
    #[derive(Serialize)]
    struct OAuthErrorBody<'a> {
        error: &'a str,
        error_description: &'a str,
    }

    let mut response = (
        status,
        Json(OAuthErrorBody {
            error,
            error_description: description,
        }),
    )
        .into_response();

    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));

    response
}

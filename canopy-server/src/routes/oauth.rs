use super::{
    ApiError, ErrorResponse,
    extractors::origin::{RequestOrigins, VerifiedOrigin},
    no_store,
};
use utoipa_axum::{router::OpenApiRouter, routes};
use {
    crate::routes::{
        auth::{
            LoginResponse,
            cookies::AuthCookies,
            http::{LoginHttpResponse, login_cookie_header},
        },
        extractors::session::AuthenticatedSession,
    },
    axum::{
        Extension, Json, Router,
        extract::{Query, Request, State},
        http::{HeaderMap, HeaderValue, StatusCode, header},
        response::{IntoResponse, Redirect, Response},
        routing::{get, post},
    },
    axum_extra::extract::{
        WithRejection,
        cookie::{Cookie, CookieJar, SameSite},
    },
    canopy_server_repositories::tenant::TenantSlug,
    canopy_services::authn::{
        AuthenticationService, AuthenticationServiceError,
        oauth::{
            AuthorizationServer, CanopyAuthorizationRequest, CanopyOAuthSubject, OAuthConsentError,
            OAuthConsentService, Storage,
        },
    },
    oauth_as::{AuthorizationService, ServiceBuilder, SystemClock},
    std::sync::Arc,
    time::OffsetDateTime,
    tracing::Instrument,
    uuid::Uuid,
};

#[derive(serde::Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
struct ConsentQuery {
    #[param(format = "uuid")]
    txn: String,
}

#[derive(Debug, serde::Serialize, utoipa::ToSchema)]
struct ConsentDetails {
    transaction_id: Uuid,
    client_id: String,
    client_name: String,
    client_host: String,
    redirect_host: String,
    redirect_is_loopback: bool,
    resource: String,
    scopes: Vec<String>,
    tenant_slug: String,
    user_display_name: String,
    user_email: String,
}

impl From<canopy_services::authn::oauth::ConsentDetails> for ConsentDetails {
    fn from(value: canopy_services::authn::oauth::ConsentDetails) -> Self {
        Self {
            transaction_id: value.transaction_id,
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

#[derive(Debug, serde::Deserialize, utoipa::ToSchema)]
struct ConsentLoginRequest {
    #[schema(format = "uuid")]
    txn: String,
    tenant_slug: String,
}

#[derive(Debug, serde::Deserialize, utoipa::ToSchema)]
struct ConsentDecision {
    #[schema(format = "uuid")]
    txn: String,
    approved: bool,
}

#[derive(Debug, serde::Serialize, utoipa::ToSchema)]
struct ConsentDecisionResponse {
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    redirect_url: Option<String>,
}

impl From<Option<canopy_services::authn::oauth::AuthorizationRedirect>>
    for ConsentDecisionResponse
{
    fn from(value: Option<canopy_services::authn::oauth::AuthorizationRedirect>) -> Self {
        Self {
            redirect_url: value.map(|redirect| redirect.location),
        }
    }
}

pub fn consent_router<S>() -> OpenApiRouter<S>
where
    S: Clone + Send + Sync + 'static,
    RequestOrigins: axum::extract::FromRef<S>,
{
    no_store(
        OpenApiRouter::default()
            .routes(routes!(get_oauth_consent))
            .routes(routes!(login_oauth_consent))
            .routes(routes!(submit_oauth_consent))
            .routes(routes!(list_grants))
            .routes(routes!(revoke_grant)),
    )
}

#[derive(serde::Serialize, utoipa::ToSchema)]
struct Grant {
    id: String,
    client_id: String,
    scopes: Vec<String>,
    resources: Vec<String>,
}

#[utoipa::path(
    get,
    path = "/api/oauth/grants",
    tag = "oauth",
    operation_id = "list_grants",
    security(("session" = [])),
    responses(
        (status = 200, description = "Connected applications", body = Vec<Grant>),
        (status = 401, description = "Authentication required", body = ErrorResponse),
        (status = 500, description = "Unable to list grants", body = ErrorResponse),
    )
)]
async fn list_grants(
    session: AuthenticatedSession,
    Extension(oauth): Extension<Arc<OAuthConsentService>>,
) -> Result<Json<Vec<Grant>>, ApiError> {
    let subject = CanopyOAuthSubject::new(session.tenant_id(), session.user_id());
    let grants = oauth.list_active_grants(subject).await?;

    Ok(Json(
        grants
            .iter()
            .map(|grant| Grant {
                id: grant.consent_id.to_string(),
                client_id: grant.client_id.to_string(),
                scopes: grant.scope.iter().map(|s| s.as_str().to_owned()).collect(),
                resources: grant.resource.clone(),
            })
            .collect(),
    ))
}

#[utoipa::path(
    delete,
    path = "/api/oauth/grants/{id}",
    tag = "oauth",
    operation_id = "revoke_grant",
    params(("id" = String, Path)),
    security(("session" = [])),
    responses(
        (status = 204, description = "Grant removed"),
        (status = 401, description = "Authentication required", body = ErrorResponse),
        (status = 403, description = "Invalid origin", body = ErrorResponse),
        (status = 404, description = "Grant not found", body = ErrorResponse),
        (status = 500, description = "Unable to revoke grant", body = ErrorResponse),
    )
)]
async fn revoke_grant(
    _: VerifiedOrigin,
    session: AuthenticatedSession,
    Extension(oauth): Extension<Arc<OAuthConsentService>>,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> Result<StatusCode, ApiError> {
    let subject = CanopyOAuthSubject::new(session.tenant_id(), session.user_id());

    if !oauth.revoke_user_grant(subject, &id).await? {
        return Err(ApiError::new(StatusCode::NOT_FOUND, "Grant not found"));
    }

    Ok(StatusCode::NO_CONTENT)
}

/// Read a pending authorization using its browser binding cookie.
#[utoipa::path(
    get,
    path = "/api/oauth/consent",
    tag = "oauth",
    operation_id = "get_oauth_consent",
    params(ConsentQuery),
    responses(
        (status = 200, description = "Authorization details", body = ConsentDetails),
        (status = 400, description = "Invalid authorization request or missing binding cookie", body = ErrorResponse),
        (status = 401, description = "Authentication required", body = ErrorResponse),
        (status = 403, description = "Access denied", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse),
    )
)]
async fn get_oauth_consent(
    Extension(oauth): Extension<Arc<OAuthConsentService>>,
    cookies: CookieJar,
    Extension(policy): Extension<AuthCookies>,
    WithRejection(Query(ConsentQuery { txn }), _): WithRejection<Query<ConsentQuery>, ApiError>,
) -> Result<Json<ConsentDetails>, ApiError> {
    let txn_id = txn
        .parse::<Uuid>()
        .map_err(|_| ApiError::new(StatusCode::BAD_REQUEST, "Invalid authorization request"))?;

    let cookie_name = policy.oauth_name(&txn);

    let browser_binding = cookies
        .get(&cookie_name)
        .map(|cookie| cookie.value())
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::BAD_REQUEST,
                "Missing authorization session cookie",
            )
        })?;

    let value = oauth.get_consent_details(txn_id, browser_binding).await?;

    Ok(Json(ConsentDetails::from(value)))
}

/// Start tenant OIDC sign-in for a pending OAuth authorization transaction.
#[utoipa::path(
    post,
    path = "/api/oauth/consent/login",
    tag = "oauth",
    operation_id = "login_oauth_consent",
    request_body = ConsentLoginRequest,
    responses(
        (status = 200, description = "Identity provider redirect URL and expiration", body = LoginResponse,
            headers(("Set-Cookie" = String, description = "Set the login binding cookie"))),
        (status = 400, description = "Invalid authorization request, tenant slug, or missing binding cookie", body = ErrorResponse),
        (status = 401, description = "Requested tenant mismatch", body = ErrorResponse),
        (status = 403, description = "Access denied", body = ErrorResponse),
        (status = 404, description = "Tenant not found", body = ErrorResponse),
        (status = 413, description = "Body too large", body = ErrorResponse),
        (status = 415, description = "Expected JSON", body = ErrorResponse),
        (status = 422, description = "Invalid request fields", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse),
        (status = 502, description = "Identity provider unavailable", body = ErrorResponse),
    )
)]
async fn login_oauth_consent(
    _: VerifiedOrigin,
    Extension(oauth): Extension<Arc<OAuthConsentService>>,
    Extension(auth): Extension<Arc<AuthenticationService>>,
    cookies: CookieJar,
    Extension(policy): Extension<AuthCookies>,
    WithRejection(Json(ConsentLoginRequest { txn, tenant_slug }), _): WithRejection<
        Json<ConsentLoginRequest>,
        ApiError,
    >,
) -> Result<impl IntoResponse, ApiError> {
    let txn_id = txn
        .parse::<Uuid>()
        .map_err(|_| ApiError::new(StatusCode::BAD_REQUEST, "Invalid authorization request"))?;

    let cookie_name = policy.oauth_name(&txn);

    let browser_binding = cookies
        .get(&cookie_name)
        .map(|cookie| cookie.value())
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::BAD_REQUEST,
                "Missing authorization session cookie",
            )
        })?;

    let slug = oauth
        .validate_pending_for_login(txn_id, browser_binding, &tenant_slug)
        .await?;

    let login = auth.login_tenant_for_oauth(slug.as_ref(), txn_id).await?;
    let response = LoginHttpResponse::try_from((login, policy))?;

    Ok(([(header::SET_COOKIE, response.cookie)], Json(response.body)))
}

/// Approve or deny a pending authorization and clear its binding cookie.
#[utoipa::path(
    post,
    path = "/api/oauth/consent/decision",
    tag = "oauth",
    operation_id = "submit_oauth_consent",
    request_body = ConsentDecision,
    responses(
        (status = 200, description = "Optional client redirect", body = ConsentDecisionResponse,
            headers(("Set-Cookie" = String, description = "Clear the authorization binding cookie"))),
        (status = 400, description = "Invalid authorization request or missing binding cookie", body = ErrorResponse),
        (status = 401, description = "Authentication required", body = ErrorResponse),
        (status = 403, description = "Access denied", body = ErrorResponse),
        (status = 413, description = "Body too large", body = ErrorResponse),
        (status = 415, description = "Expected JSON", body = ErrorResponse),
        (status = 422, description = "Invalid request fields", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse),
    )
)]
async fn submit_oauth_consent(
    _: VerifiedOrigin,
    Extension(oauth): Extension<Arc<OAuthConsentService>>,
    cookies: CookieJar,
    Extension(policy): Extension<AuthCookies>,
    WithRejection(Json(ConsentDecision { txn, approved }), _): WithRejection<
        Json<ConsentDecision>,
        ApiError,
    >,
) -> Result<impl IntoResponse, ApiError> {
    let txn_id = txn
        .parse::<Uuid>()
        .map_err(|_| ApiError::new(StatusCode::BAD_REQUEST, "Invalid authorization request"))?;

    let cookie_name = policy.oauth_name(&txn);

    let browser_binding = cookies
        .get(&cookie_name)
        .map(|cookie| cookie.value())
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::BAD_REQUEST,
                "Missing authorization session cookie",
            )
        })?;

    let redirect = if approved {
        oauth.approve_authorization(txn_id, browser_binding).await?
    } else {
        oauth.deny_authorization(txn_id, browser_binding).await?
    };

    let cookies = cookies.add(clear_root_cookie(cookie_name, policy));

    Ok((cookies, Json(ConsentDecisionResponse::from(Some(redirect)))))
}

impl From<OAuthConsentError> for ApiError {
    fn from(error: OAuthConsentError) -> Self {
        let (status, message) = match error {
            OAuthConsentError::InvalidTransaction => (
                StatusCode::BAD_REQUEST,
                "Authorization request is invalid or expired",
            ),
            OAuthConsentError::InvalidTenantSlug => {
                (StatusCode::BAD_REQUEST, "Invalid tenant slug")
            }
            OAuthConsentError::AuthenticationRequired => {
                (StatusCode::UNAUTHORIZED, "Authentication is required")
            }
            OAuthConsentError::TenantMismatch => (
                StatusCode::UNAUTHORIZED,
                "Authentication is required for the requested tenant",
            ),
            OAuthConsentError::AccountUnavailable => {
                (StatusCode::FORBIDDEN, "Account is not active")
            }
            OAuthConsentError::ForbiddenScope => (
                StatusCode::FORBIDDEN,
                "Tenant management role required for requested scopes",
            ),
            _ => (
                StatusCode::INTERNAL_SERVER_ERROR,
                "Unable to process authorization request",
            ),
        };

        Self::new(status, message)
    }
}

const MAX_CONCURRENT_AUTHORIZATIONS: usize = 32;

/// Mounts the canonical `oauth-as` HTTP endpoints (`/.well-known/oauth-authorization-server`,
/// `/token`, `/revoke`) alongside Canopy's browser-bound `/authorize` handoff.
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

async fn handle_oauth_as<S: Storage + Send + Sync + 'static>(
    State(service): State<AuthorizationService<S, SystemClock>>,
    request: Request,
) -> Response {
    match tokio::spawn(async move { service.handle(request).await }.in_current_span()).await {
        Ok(response) => response.map(|body| axum::body::Body::from(body.into_bytes())),
        Err(error) => {
            tracing::error!(%error, "OAuth authorization server task failed");

            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

pub(crate) async fn api_metadata(
    Extension(service): Extension<Arc<canopy_services::authn::oauth::OAuthResourceService>>,
) -> impl IntoResponse {
    Json(service.resource_metadata(&format!("{}/api", service.issuer())))
}

async fn authorize(
    State(oauth): State<Arc<OAuthConsentService>>,
    headers: HeaderMap,
    Extension(auth): Extension<Arc<AuthenticationService>>,
    Extension(policy): Extension<AuthCookies>,
    Query(params): Query<Vec<(String, String)>>,
) -> Response {
    if is_prefetch_request(&headers) {
        return authorize_error_response(OAuthConsentError::Direct(
            oauth_as::ErrorResponse::new(oauth_as::ErrorCode::InvalidRequest)
                .with_description("Prefetch requests are not permitted on /authorize"),
        ));
    }

    let mut tenant_slug: Option<TenantSlug> = None;
    let mut oauth_params = Vec::with_capacity(params.len());

    for (key, value) in params {
        if key == "tenant" {
            if tenant_slug.is_some() {
                return authorize_error_response(OAuthConsentError::Direct(
                    oauth_as::ErrorResponse::new(oauth_as::ErrorCode::InvalidRequest)
                        .with_description("Duplicate tenant parameter"),
                ));
            }

            let Ok(slug) = TenantSlug::try_from(value.trim().to_owned()) else {
                return authorize_error_response(OAuthConsentError::Direct(
                    oauth_as::ErrorResponse::new(oauth_as::ErrorCode::InvalidRequest)
                        .with_description("Invalid tenant parameter"),
                ));
            };

            tenant_slug = Some(slug);
        } else {
            oauth_params.push((key, value));
        }
    }

    let request = CanopyAuthorizationRequest::from_pairs(oauth_params);

    let started = match oauth
        .start_authorization(request, tenant_slug.clone())
        .await
    {
        Ok(started) => started,
        Err(OAuthConsentError::AuthorizationRedirectError { location }) => {
            let error_code = location.parse::<axum::http::Uri>().ok().and_then(|uri| {
                uri.query()
                    .and_then(|query| {
                        query
                            .split('&')
                            .find_map(|pair| pair.strip_prefix("error="))
                    })
                    .map(str::to_owned)
            });

            tracing::warn!(
                error = ?error_code,
                "OAuth authorization request redirected error to client"
            );

            return with_authorize_security_headers(Redirect::to(&location).into_response());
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

    if let Some(slug) = tenant_slug {
        let login = match auth
            .login_tenant_for_oauth(slug.as_ref(), started.transaction_id)
            .await
        {
            Ok(login) => login,
            Err(error) => {
                let oauth_error = match error {
                    AuthenticationServiceError::TenantNotFound
                    | AuthenticationServiceError::TenantDisabled => "access_denied",
                    AuthenticationServiceError::ProviderDiscovery
                    | AuthenticationServiceError::ProviderTokenRequest => "temporarily_unavailable",
                    _ => "server_error",
                };

                return match oauth
                    .fail_pending_authorization(started.transaction_id, oauth_error)
                    .await
                {
                    Ok(redirect) => with_authorize_security_headers(
                        Redirect::to(&redirect.location).into_response(),
                    ),
                    Err(fail_error) => authorize_error_response(fail_error),
                };
            }
        };

        let Ok(login_cookie) = login_cookie_header(&login, policy) else {
            return authorize_error_response(OAuthConsentError::Internal(anyhow::anyhow!(
                "invalid login cookie header"
            )));
        };

        let mut response = with_authorize_security_headers(
            Redirect::to(login.authorization_url.as_str()).into_response(),
        );

        response
            .headers_mut()
            .append(header::SET_COOKIE, cookie_header);

        response
            .headers_mut()
            .append(header::SET_COOKIE, login_cookie);

        return response;
    }

    let consent_location = format!("/oauth/consent?txn={txn}");

    let mut response =
        with_authorize_security_headers(Redirect::to(&consent_location).into_response());
    response
        .headers_mut()
        .append(header::SET_COOKIE, cookie_header);

    response
}

fn clear_root_cookie(name: String, policy: AuthCookies) -> Cookie<'static> {
    Cookie::build((name, ""))
        .http_only(true)
        .secure(policy.secure())
        .same_site(SameSite::Lax)
        .path("/")
        .expires(OffsetDateTime::UNIX_EPOCH)
        .max_age(time::Duration::ZERO)
        .build()
}

fn is_prefetch_request(headers: &HeaderMap) -> bool {
    let sec_purpose = headers
        .get("sec-purpose")
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| {
            let lower = value.to_ascii_lowercase();

            lower.contains("prefetch") || lower.contains("prerender")
        });

    let purpose = headers
        .get("purpose")
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.eq_ignore_ascii_case("prefetch"));

    sec_purpose || purpose
}

fn with_authorize_security_headers(mut response: Response) -> Response {
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("frame-ancestors 'none'"),
    );

    response
}

fn authorize_error_response(error: OAuthConsentError) -> Response {
    let response = match error {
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
        OAuthConsentError::AccountUnavailable | OAuthConsentError::ForbiddenScope => (
            StatusCode::FORBIDDEN,
            Json(
                oauth_as::ErrorResponse::new(oauth_as::ErrorCode::AccessDenied)
                    .with_description("Account is not permitted to authorize requested scopes"),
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

    with_authorize_security_headers(response)
}

#[cfg(test)]
mod tests;

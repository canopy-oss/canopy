use crate::routes::ApiError;
use axum::{
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Redirect, Response},
};
use axum_extra::extract::cookie::{Cookie, CookieJar, SameSite};
use canopy_services::authn::{
    AuthenticationServiceError, LoginCallback, LoginSession, OAuthLoginResult, TenantLogin,
    oauth::{CanopyOAuthSubject, OAuthConsentService, OAuthLoginCompletion},
    valid_login_secret, valid_return_path,
};
use time::OffsetDateTime;
use uuid::Uuid;

use super::{LoginResponse, cookies::AuthCookies};

#[cfg(test)]
mod tests;

#[derive(serde::Deserialize)]
pub(super) struct CallbackQuery {
    pub state: String,
    pub code: Option<String>,
    pub iss: Option<String>,
    pub error: Option<String>,
}

pub(super) struct CallbackHttpRequest {
    pub tenant_slug: String,
    pub callback: LoginCallback,
}

impl TryFrom<(String, CallbackQuery, &CookieJar, AuthCookies)> for CallbackHttpRequest {
    type Error = ApiError;

    fn try_from(
        (tenant_slug, query, cookies, policy): (String, CallbackQuery, &CookieJar, AuthCookies),
    ) -> Result<Self, Self::Error> {
        if !valid_login_secret(&query.state) {
            return Err(AuthenticationServiceError::InvalidLoginTransaction.into());
        }

        let browser_binding = cookies
            .get(&policy.login_name(&query.state))
            .map(|cookie| cookie.value().to_owned());

        Ok(Self {
            tenant_slug,
            callback: LoginCallback {
                state: query.state,
                code: query.code,
                issuer: query.iss,
                error: query.error,
                browser_binding,
            },
        })
    }
}

/// Validated redirect target and `Set-Cookie` headers produced by completing login or registration.
pub(crate) struct AuthCompletion {
    pub redirect_url: String,
    pub cookies: Vec<HeaderValue>,
}

pub(crate) fn session_cookie_header(
    tenant_slug: &str,
    token: String,
    expires_at: chrono::DateTime<chrono::Utc>,
    policy: AuthCookies,
) -> Result<HeaderValue, ApiError> {
    let expiry = OffsetDateTime::from_unix_timestamp(expires_at.timestamp())
        .map_err(|_| ApiError::unavailable())?;

    let cookie = Cookie::build((policy.session_name(), token))
        .http_only(true)
        .secure(policy.secure())
        .same_site(SameSite::Lax)
        .path(AuthCookies::tenant_session_path(tenant_slug))
        .expires(expiry)
        .build();

    cookie_header(cookie)
}

pub(crate) fn registration_session_completion(
    tenant_slug: &str,
    token: String,
    expires_at: chrono::DateTime<chrono::Utc>,
    return_path: String,
    policy: AuthCookies,
) -> Result<AuthCompletion, ApiError> {
    if !valid_return_path(&return_path) {
        return Err(ApiError::unavailable());
    }

    let session_cookie = session_cookie_header(tenant_slug, token, expires_at, policy)?;

    Ok(AuthCompletion {
        redirect_url: return_path,
        cookies: vec![session_cookie],
    })
}

pub(crate) fn web_session_completion(
    session: LoginSession,
    policy: AuthCookies,
) -> Result<AuthCompletion, ApiError> {
    if !valid_login_secret(&session.state) || !valid_return_path(&session.return_path) {
        return Err(ApiError::unavailable());
    }

    let session_cookie = session_cookie_header(
        &session.tenant_slug,
        session.token,
        session.expires_at,
        policy,
    )?;
    let clear_login = cookie_header(clear_root_cookie(policy.login_name(&session.state), policy))?;

    Ok(AuthCompletion {
        redirect_url: session.return_path,
        cookies: vec![session_cookie, clear_login],
    })
}

pub(crate) fn oauth_completion_result(
    state: &str,
    transaction_id: Uuid,
    completion: OAuthLoginCompletion,
    policy: AuthCookies,
) -> Result<AuthCompletion, ApiError> {
    if !valid_login_secret(state) {
        return Err(ApiError::unavailable());
    }

    let clear_login = cookie_header(clear_root_cookie(policy.login_name(state), policy))?;

    let (redirect_url, cookies) = match completion {
        OAuthLoginCompletion::Approved(redirect) => {
            let clear_oauth = cookie_header(clear_root_cookie(
                policy.oauth_name(&transaction_id.to_string()),
                policy,
            ))?;

            (redirect.location, vec![clear_login, clear_oauth])
        }
        OAuthLoginCompletion::RequiresConsent { transaction_id } => (
            format!("/oauth/consent?txn={transaction_id}"),
            vec![clear_login],
        ),
    };

    Ok(AuthCompletion {
        redirect_url,
        cookies,
    })
}

pub(crate) async fn complete_oauth_login_outcome(
    oauth_login: OAuthLoginResult,
    oauth: &OAuthConsentService,
    cookies: &CookieJar,
    policy: AuthCookies,
) -> Result<AuthCompletion, ApiError> {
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

    oauth_completion_result(
        &oauth_login.state,
        oauth_login.oauth_transaction_id,
        completion,
        policy,
    )
}

pub(super) struct CallbackHttpResponse(pub Response);

impl CallbackHttpResponse {
    pub(super) fn from_oauth_completion(completion: AuthCompletion) -> Self {
        let mut response = Redirect::to(&completion.redirect_url).into_response();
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

        for cookie in completion.cookies {
            response.headers_mut().append(header::SET_COOKIE, cookie);
        }

        Self(response)
    }

    #[cfg(test)]
    pub(super) fn oauth_completion(
        state: &str,
        transaction_id: Uuid,
        completion: OAuthLoginCompletion,
        policy: AuthCookies,
    ) -> Result<Self, ApiError> {
        let completion = oauth_completion_result(state, transaction_id, completion, policy)?;

        Ok(Self::from_oauth_completion(completion))
    }
}

impl TryFrom<(LoginSession, AuthCookies)> for CallbackHttpResponse {
    type Error = ApiError;

    fn try_from((session, policy): (LoginSession, AuthCookies)) -> Result<Self, Self::Error> {
        let completion = web_session_completion(session, policy)?;
        let mut response = Redirect::to(&completion.redirect_url).into_response();

        for cookie in completion.cookies {
            response.headers_mut().append(header::SET_COOKIE, cookie);
        }

        Ok(Self(response))
    }
}

fn cookie_header(cookie: Cookie<'static>) -> Result<HeaderValue, ApiError> {
    HeaderValue::from_str(&cookie.to_string()).map_err(|_| ApiError::unavailable())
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

pub(crate) struct LoginHttpResponse {
    pub body: LoginResponse,
    pub cookie: HeaderValue,
}

pub(crate) fn login_cookie_header(
    login: &TenantLogin,
    policy: AuthCookies,
) -> Result<HeaderValue, ApiError> {
    let expiry = OffsetDateTime::from_unix_timestamp(login.expires_at.timestamp())
        .map_err(|_| ApiError::unavailable())?;

    let cookie = Cookie::build((
        policy.login_name(login.state.secret()),
        login.browser_binding.secret().clone(),
    ))
    .http_only(true)
    .secure(policy.secure())
    .same_site(SameSite::Lax)
    .path("/")
    .expires(expiry)
    .build();

    HeaderValue::from_str(&cookie.to_string()).map_err(|_| ApiError::unavailable())
}

impl TryFrom<(TenantLogin, AuthCookies)> for LoginHttpResponse {
    type Error = ApiError;

    fn try_from((login, policy): (TenantLogin, AuthCookies)) -> Result<Self, Self::Error> {
        let cookie = login_cookie_header(&login, policy)?;

        Ok(Self {
            body: login.into(),
            cookie,
        })
    }
}

impl ApiError {
    pub(in crate::routes) fn unavailable() -> Self {
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, "Login is unavailable")
    }
}

impl From<AuthenticationServiceError> for ApiError {
    fn from(error: AuthenticationServiceError) -> Self {
        let (status, message) = match error {
            AuthenticationServiceError::InvalidTenantSlug => {
                (StatusCode::BAD_REQUEST, "Invalid tenant slug")
            }
            AuthenticationServiceError::TenantNotFound => {
                (StatusCode::NOT_FOUND, "Tenant was not found")
            }
            AuthenticationServiceError::TenantDisabled => {
                (StatusCode::FORBIDDEN, "Tenant authentication is disabled")
            }
            AuthenticationServiceError::InactiveUser
            | AuthenticationServiceError::UnverifiedEmail => {
                (StatusCode::FORBIDDEN, "Login is not permitted")
            }
            AuthenticationServiceError::ProviderDiscovery => {
                tracing::warn!("OIDC provider discovery failed");

                (StatusCode::BAD_GATEWAY, "Identity provider is unavailable")
            }
            AuthenticationServiceError::InvalidLoginTransaction
            | AuthenticationServiceError::InvalidAuthorizationResponse => {
                (StatusCode::BAD_REQUEST, "Invalid or expired login")
            }
            AuthenticationServiceError::AuthorizationDenied => {
                (StatusCode::FORBIDDEN, "Authorization was declined")
            }
            AuthenticationServiceError::InvalidIdentityToken => (
                StatusCode::UNAUTHORIZED,
                "Identity provider response was rejected",
            ),
            AuthenticationServiceError::InvalidSessionToken => {
                (StatusCode::UNAUTHORIZED, "Authentication is required")
            }
            AuthenticationServiceError::ProviderTokenRequest => {
                (StatusCode::BAD_GATEWAY, "Identity provider is unavailable")
            }
            AuthenticationServiceError::Grants(_)
            | AuthenticationServiceError::InvalidSessionConfiguration
            | AuthenticationServiceError::SessionRepository(_) => {
                tracing::error!(%error, "session request failed");

                return Self::unavailable();
            }
            AuthenticationServiceError::InvalidOidcConfiguration
            | AuthenticationServiceError::UnsupportedProvider => {
                tracing::error!(%error, "tenant authentication configuration is unusable");

                return Self::unavailable();
            }
            AuthenticationServiceError::Passkey(err) => return err.into(),
            AuthenticationServiceError::Repository(_)
            | AuthenticationServiceError::TenantRepository(_)
            | AuthenticationServiceError::PendingLoginRepository(_) => {
                tracing::error!(%error, "authentication repository request failed");

                return Self::unavailable();
            }
        };

        Self::new(status, message)
    }
}

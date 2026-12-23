use crate::routes::ApiError;
use axum::{
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Redirect, Response},
};
use axum_extra::extract::cookie::{Cookie, CookieJar, SameSite};
use canopy_server_repositories::tenant::TenantId;
use canopy_services::authn::{
    AuthenticationServiceError, LoginCallback, LoginSession, TenantLogin,
    oauth::OAuthLoginCompletion, valid_login_secret, valid_return_path,
};
use time::OffsetDateTime;
use uuid::Uuid;

use super::{LoginResponse, cookies::AuthCookies};

#[cfg(test)]
mod tests;

#[derive(serde::Deserialize)]
pub(super) struct CallbackQuery {
    pub tenant_id: String,
    pub state: String,
    pub code: Option<String>,
    pub iss: Option<String>,
    pub error: Option<String>,
}

pub(super) struct CallbackHttpRequest {
    pub tenant_id: TenantId,
    pub callback: LoginCallback,
}

impl TryFrom<(CallbackQuery, &CookieJar, AuthCookies)> for CallbackHttpRequest {
    type Error = ApiError;

    fn try_from(
        (query, cookies, policy): (CallbackQuery, &CookieJar, AuthCookies),
    ) -> Result<Self, Self::Error> {
        let tenant_id = query.tenant_id.parse().map_err(ApiError::from)?;

        if !valid_login_secret(&query.state) {
            return Err(AuthenticationServiceError::InvalidLoginTransaction.into());
        }

        let browser_binding = cookies
            .get(&policy.login_name(&query.state))
            .map(|cookie| cookie.value().to_owned());

        Ok(Self {
            tenant_id,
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

pub(super) struct CallbackHttpResponse(pub Response);

impl CallbackHttpResponse {
    pub(super) fn oauth_completion(
        state: &str,
        transaction_id: Uuid,
        completion: OAuthLoginCompletion,
        policy: AuthCookies,
    ) -> Result<Self, ApiError> {
        if !valid_login_secret(state) {
            return Err(ApiError::unavailable());
        }

        let clear_login = clear_root_cookie(policy.login_name(state), policy);

        let (location, cookies) = match completion {
            OAuthLoginCompletion::Approved(redirect) => {
                let clear_oauth =
                    clear_root_cookie(policy.oauth_name(&transaction_id.to_string()), policy);

                (redirect.location, vec![clear_login, clear_oauth])
            }
            OAuthLoginCompletion::RequiresConsent { transaction_id } => (
                format!("/oauth/consent?txn={transaction_id}"),
                vec![clear_login],
            ),
        };

        let mut response = Redirect::to(&location).into_response();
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

        for cookie in cookies {
            let header =
                HeaderValue::from_str(&cookie.to_string()).map_err(|_| ApiError::unavailable())?;

            response.headers_mut().append(header::SET_COOKIE, header);
        }

        Ok(Self(response))
    }
}

impl TryFrom<(LoginSession, AuthCookies)> for CallbackHttpResponse {
    type Error = ApiError;

    fn try_from((session, policy): (LoginSession, AuthCookies)) -> Result<Self, Self::Error> {
        if !valid_login_secret(&session.state) || !valid_return_path(&session.return_path) {
            return Err(ApiError::unavailable());
        }

        let expiry = OffsetDateTime::from_unix_timestamp(session.expires_at.timestamp())
            .map_err(|_| ApiError::unavailable())?;

        let tenant_path = AuthCookies::tenant_session_path(&session.tenant_slug);

        let tenant_cookie = Cookie::build((policy.session_name(), session.token))
            .http_only(true)
            .secure(policy.secure())
            .same_site(SameSite::Lax)
            .path(tenant_path)
            .expires(expiry)
            .build();

        let clear_cookie = clear_root_cookie(policy.login_name(&session.state), policy);
        let cookies = [tenant_cookie, clear_cookie];

        let mut response = Redirect::to(&session.return_path).into_response();

        for cookie in cookies {
            let header =
                HeaderValue::from_str(&cookie.to_string()).map_err(|_| ApiError::unavailable())?;

            response.headers_mut().append(header::SET_COOKIE, header);
        }

        Ok(Self(response))
    }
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

impl From<uuid::Error> for ApiError {
    fn from(_: uuid::Error) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "Invalid tenant ID")
    }
}

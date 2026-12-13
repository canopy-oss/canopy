use axum::{
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Redirect, Response},
};
use axum_extra::extract::cookie::{Cookie, CookieJar, SameSite};
use canopy_server_repositories::tenant::TenantId;
use canopy_services::authn::{
    AuthenticationServiceError, LoginCallback, LoginSession, TenantLogin, valid_login_secret,
    valid_return_path,
};
use dioxus::prelude::HttpError;
use time::OffsetDateTime;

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

impl TryFrom<(CallbackQuery, CookieJar, AuthCookies)> for CallbackHttpRequest {
    type Error = AuthHttpError;

    fn try_from(
        (query, cookies, policy): (CallbackQuery, CookieJar, AuthCookies),
    ) -> Result<Self, Self::Error> {
        let tenant_id = query.tenant_id.parse().map_err(AuthHttpError::from)?;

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

impl TryFrom<(LoginSession, AuthCookies)> for CallbackHttpResponse {
    type Error = AuthHttpError;

    fn try_from((session, policy): (LoginSession, AuthCookies)) -> Result<Self, Self::Error> {
        if !valid_login_secret(&session.state) || !valid_return_path(&session.return_path) {
            return Err(AuthHttpError::unavailable());
        }

        let expiry = OffsetDateTime::from_unix_timestamp(session.expires_at.timestamp())
            .map_err(|_| AuthHttpError::unavailable())?;

        let session_cookie = Cookie::build((policy.session_name(), session.token))
            .http_only(true)
            .secure(policy.secure())
            .same_site(SameSite::Lax)
            .path("/")
            .expires(expiry)
            .build();

        let clear_cookie = Cookie::build((policy.login_name(&session.state), ""))
            .http_only(true)
            .secure(policy.secure())
            .same_site(SameSite::Lax)
            .path("/")
            .expires(OffsetDateTime::UNIX_EPOCH)
            .max_age(time::Duration::ZERO)
            .build();

        let mut response = Redirect::to(&session.return_path).into_response();

        for cookie in [session_cookie, clear_cookie] {
            let header = HeaderValue::from_str(&cookie.to_string())
                .map_err(|_| AuthHttpError::unavailable())?;

            response.headers_mut().append(header::SET_COOKIE, header);
        }

        Ok(Self(response))
    }
}

pub(super) struct LoginHttpResponse {
    pub body: LoginResponse,
    pub cookie: HeaderValue,
}

impl TryFrom<(TenantLogin, AuthCookies)> for LoginHttpResponse {
    type Error = AuthHttpError;

    fn try_from((login, policy): (TenantLogin, AuthCookies)) -> Result<Self, Self::Error> {
        let expiry = OffsetDateTime::from_unix_timestamp(login.expires_at.timestamp())
            .map_err(|_| AuthHttpError::unavailable())?;

        // HTTP loopback development uses separate names: __Host- cookies require Secure.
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

        let cookie =
            HeaderValue::from_str(&cookie.to_string()).map_err(|_| AuthHttpError::unavailable())?;

        Ok(Self {
            body: LoginResponse {
                authorization_url: login.authorization_url.into(),
                expires_at: login.expires_at.to_rfc3339(),
            },
            cookie,
        })
    }
}

/// Local adapter so service errors can convert to Dioxus errors through `?`.
#[derive(Debug)]
pub(crate) struct AuthHttpError(HttpError);

impl From<HttpError> for AuthHttpError {
    fn from(error: HttpError) -> Self {
        Self(error)
    }
}

impl IntoResponse for AuthHttpError {
    fn into_response(self) -> Response {
        #[derive(serde::Serialize)]
        struct ErrorResponse {
            code: u16,
            message: String,
        }

        let status = self.0.status;
        let body = ErrorResponse {
            code: status.as_u16(),
            message: self.0.message.unwrap_or_else(|| status.to_string()),
        };
        let mut response = (status, axum::Json(body)).into_response();
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));

        if status == StatusCode::UNAUTHORIZED {
            response
                .headers_mut()
                .insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
        }

        response
    }
}

impl AuthHttpError {
    pub(super) fn unavailable() -> Self {
        Self(HttpError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Login is unavailable",
        ))
    }
}

impl From<AuthenticationServiceError> for AuthHttpError {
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
            AuthenticationServiceError::InvalidSessionConfiguration
            | AuthenticationServiceError::SessionSigning => {
                tracing::error!(%error, "session token issuance failed");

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

        Self(HttpError::new(status, message))
    }
}

impl From<uuid::Error> for AuthHttpError {
    fn from(_: uuid::Error) -> Self {
        Self(HttpError::new(StatusCode::BAD_REQUEST, "Invalid tenant ID"))
    }
}

impl From<AuthHttpError> for HttpError {
    fn from(error: AuthHttpError) -> Self {
        error.0
    }
}

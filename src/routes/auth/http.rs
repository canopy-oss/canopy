use axum::http::{HeaderValue, StatusCode};
use axum_extra::extract::cookie::{Cookie, SameSite};
use canopy_services::auth::{AuthServiceError, TenantLogin};
use dioxus::prelude::HttpError;
use time::OffsetDateTime;

use super::LoginResponse;

#[cfg(test)]
mod tests;

pub(super) struct LoginHttpResponse {
    pub body: LoginResponse,
    pub cookie: HeaderValue,
}

impl TryFrom<TenantLogin> for LoginHttpResponse {
    type Error = AuthHttpError;

    fn try_from(login: TenantLogin) -> Result<Self, Self::Error> {
        let expiry = OffsetDateTime::from_unix_timestamp(login.expires_at.timestamp())
            .map_err(|_| AuthHttpError::unavailable())?;

        // __Host- cookies require Secure, Path=/, and no Domain attribute.
        let cookie = Cookie::build((
            format!("__Host-canopy_login_{}", login.state.secret()),
            login.browser_binding.secret().clone(),
        ))
        .http_only(true)
        .secure(true)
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
pub(super) struct AuthHttpError(HttpError);

impl AuthHttpError {
    pub(super) fn unavailable() -> Self {
        Self(HttpError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Login is unavailable",
        ))
    }
}

impl From<AuthServiceError> for AuthHttpError {
    fn from(error: AuthServiceError) -> Self {
        let (status, message) = match error {
            AuthServiceError::TenantNotFound => (StatusCode::NOT_FOUND, "Tenant was not found"),
            AuthServiceError::TenantDisabled => {
                (StatusCode::FORBIDDEN, "Tenant authentication is disabled")
            }
            AuthServiceError::InactiveUser | AuthServiceError::UnverifiedEmail => {
                (StatusCode::FORBIDDEN, "Login is not permitted")
            }
            AuthServiceError::ProviderDiscovery => {
                tracing::warn!("OIDC provider discovery failed");

                (StatusCode::BAD_GATEWAY, "Identity provider is unavailable")
            }
            AuthServiceError::InvalidOidcConfiguration | AuthServiceError::UnsupportedProvider => {
                tracing::error!(%error, "tenant authentication configuration is unusable");

                return Self::unavailable();
            }
            AuthServiceError::Repository(_)
            | AuthServiceError::TenantRepository(_)
            | AuthServiceError::PendingLoginRepository(_) => {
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

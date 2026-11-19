use std::sync::Arc;

use super::auth::{cookies::AuthCookies, http::AuthHttpError};
use axum::{
    Extension,
    extract::FromRequestParts,
    http::{StatusCode, header, request::Parts},
};
use axum_extra::extract::cookie::CookieJar;
use canopy_server_repositories::{tenant::TenantId, users::UserId};
use canopy_services::auth::{SessionTokenVerifier, VerifiedSession};
use dioxus::prelude::HttpError;

#[cfg(test)]
pub(super) mod tests;

/// A verified Canopy session. Upstream ID tokens cannot satisfy this extractor.
pub(crate) struct AuthenticatedSession(VerifiedSession);

impl AuthenticatedSession {
    pub(crate) fn tenant_id(&self) -> TenantId {
        self.0.tenant_id
    }

    pub(crate) fn user_id(&self) -> UserId {
        self.0.user_id
    }
}

impl<S: Send + Sync> FromRequestParts<S> for AuthenticatedSession {
    type Rejection = AuthHttpError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let Extension(verifier) =
            Extension::<Arc<SessionTokenVerifier>>::from_request_parts(parts, state)
                .await
                .map_err(|_| {
                    AuthHttpError::from(HttpError::new(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "Authentication is unavailable",
                    ))
                })?;

        let policy = parts
            .extensions
            .get::<AuthCookies>()
            .copied()
            .unwrap_or_default();

        let cookies = CookieJar::from_headers(&parts.headers);
        // Explicit Bearer credentials take precedence. Invalid headers never fall back to a cookie.
        let token = if parts.headers.contains_key(header::AUTHORIZATION) {
            let mut headers = parts.headers.get_all(header::AUTHORIZATION).iter();
            let authorization = headers
                .next()
                .and_then(|value| value.to_str().ok())
                .ok_or_else(unauthorized)?;

            if headers.next().is_some() {
                return Err(unauthorized());
            }

            let (scheme, token) = authorization.split_once(' ').ok_or_else(unauthorized)?;

            if !scheme.eq_ignore_ascii_case("Bearer")
                || token.is_empty()
                || token.chars().any(char::is_whitespace)
            {
                return Err(unauthorized());
            }

            token
        } else {
            cookies
                .get(policy.session_name())
                .map(|cookie| cookie.value())
                .ok_or_else(unauthorized)?
        };
        let session = verifier.verify(token).map_err(|_| unauthorized())?;

        Ok(Self(session))
    }
}

fn unauthorized() -> AuthHttpError {
    canopy_services::auth::AuthServiceError::InvalidSessionToken.into()
}

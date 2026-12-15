use std::sync::Arc;

use crate::routes::{ApiError, auth::cookies::AuthCookies};
use axum::{
    extract::FromRequestParts,
    http::{StatusCode, header, request::Parts},
};
use axum_extra::extract::cookie::CookieJar;
use canopy_server_repositories::{session::Session, tenant::TenantId, users::UserId};
use canopy_services::{
    authn::{AuthenticatedPrincipal, SessionService},
    oauth::{ApiScope, OAuthResourceError, OAuthResourceService},
};

pub(crate) struct AuthenticatedSession(Session);

impl AuthenticatedSession {
    pub(crate) fn session(&self) -> &Session {
        &self.0
    }

    pub(crate) fn tenant_id(&self) -> TenantId {
        self.0.tenant_id
    }

    pub(crate) fn user_id(&self) -> UserId {
        self.0.user_id
    }

    pub(crate) fn id(&self) -> uuid::Uuid {
        self.0.id
    }

    pub(crate) fn principal(&self) -> AuthenticatedPrincipal {
        AuthenticatedPrincipal::session(self.tenant_id(), self.user_id(), self.id())
    }
}

impl<S: Send + Sync> FromRequestParts<S> for AuthenticatedSession {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, ApiError> {
        if parts.headers.contains_key(header::AUTHORIZATION) {
            return Err(unauthorized());
        }

        if !parts.method.is_safe()
            && let Some(origins) = parts
                .extensions
                .get::<crate::routes::extractors::origin::RequestOrigins>()
                .cloned()
        {
            crate::routes::extractors::origin::VerifiedOrigin::from_request_parts(parts, &origins)
                .await?;
        }

        let policy = parts
            .extensions
            .get::<AuthCookies>()
            .copied()
            .unwrap_or_default();

        let cookies = CookieJar::from_headers(&parts.headers);

        let cookie = cookies
            .get(policy.session_name())
            .ok_or_else(unauthorized)?;

        let service = parts
            .extensions
            .get::<Arc<SessionService>>()
            .ok_or_else(ApiError::unavailable)?;

        Ok(Self(service.verify(cookie.value()).await?))
    }
}

pub(crate) struct ApiPrincipal(pub AuthenticatedPrincipal);

impl<S: Send + Sync> FromRequestParts<S> for ApiPrincipal {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, ApiError> {
        let mut headers = parts.headers.get_all(header::AUTHORIZATION).iter();

        let Some(value) = headers.next() else {
            return Ok(Self(
                AuthenticatedSession::from_request_parts(parts, state)
                    .await?
                    .principal(),
            ));
        };

        let (scheme, token) = value
            .to_str()
            .ok()
            .and_then(|v| v.split_once(' '))
            .ok_or_else(unauthorized)?;

        if headers.next().is_some()
            || !scheme.eq_ignore_ascii_case("bearer")
            || token.is_empty()
            || token.chars().any(char::is_whitespace)
        {
            return Err(unauthorized());
        }

        let service = parts
            .extensions
            .get::<Arc<OAuthResourceService>>()
            .ok_or_else(unauthorized)?;

        let scope = if parts.method.is_safe() {
            ApiScope::Read
        } else {
            ApiScope::Write
        };

        service
            .authenticate_api(token, scope)
            .await
            .map(Self)
            .map_err(|error| match error {
                OAuthResourceError::InvalidToken => unauthorized(),
                OAuthResourceError::InsufficientScope => {
                    ApiError::new(StatusCode::FORBIDDEN, "Insufficient scope")
                }
                OAuthResourceError::Internal(_) => ApiError::unavailable(),
            })
    }
}

fn unauthorized() -> ApiError {
    canopy_services::authn::AuthenticationServiceError::InvalidSessionToken.into()
}

#[cfg(test)]
pub(in crate::routes) mod tests {
    use canopy_server_repositories::session::MockSessionRepository;
    use chrono::{Duration, Utc};
    use uuid::Uuid;

    use super::*;

    pub(in crate::routes) fn cookie(id: Uuid) -> String {
        format!("__Host-canopy_session={}{}", "x".repeat(11), id.simple())
    }

    pub(in crate::routes) fn verifier() -> Arc<SessionService> {
        let mut repo = MockSessionRepository::new();

        repo.expect_find().returning(|hash| {
            let now = Utc::now();

            let Some(user_id) = [2, 4, 5].into_iter().map(Uuid::from_u128).find(|id| {
                let token = cookie(*id);

                canopy_services::authn::session_hash(token.split_once('=').unwrap().1) == hash
            }) else {
                return Ok(None);
            };

            Ok(Some(Session {
                id: Uuid::from_u128(8),
                tenant_id: Uuid::from_u128(1).into(),
                user_id: user_id.into(),
                token_hash: hash.to_vec(),
                identity_provider_issuer: String::new(),
                authenticated_at: now,
                created_at: now,
                expires_at: now + Duration::hours(1),
                revoked_at: None,
            }))
        });

        Arc::new(
            SessionService::new(
                Arc::new(repo),
                canopy_services::authn::SessionConfig::default(),
            )
            .unwrap(),
        )
    }

    #[tokio::test]
    async fn bearer_never_falls_back_to_cookie_or_authorizes_consent() {
        let cookie = cookie(Uuid::from_u128(2));

        let (mut parts, _) = axum::http::Request::builder()
            .header(header::COOKIE, &cookie)
            .extension(verifier())
            .body(())
            .unwrap()
            .into_parts();

        assert!(
            ApiPrincipal::from_request_parts(&mut parts, &())
                .await
                .is_ok()
        );

        parts
            .headers
            .insert(header::AUTHORIZATION, "Bearer invalid".parse().unwrap());

        assert!(
            AuthenticatedSession::from_request_parts(&mut parts, &())
                .await
                .is_err()
        );

        assert!(
            ApiPrincipal::from_request_parts(&mut parts, &())
                .await
                .is_err()
        );
    }
}

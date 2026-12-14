use std::sync::Arc;

use crate::routes::auth::{cookies::AuthCookies, http::AuthHttpError};
use axum::{
    Extension,
    extract::FromRequestParts,
    http::{StatusCode, header, request::Parts},
};
use axum_extra::extract::cookie::CookieJar;
use canopy_server_repositories::{tenant::TenantId, users::UserId};
use canopy_services::authn::{SessionTokenVerifier, VerifiedSession};
use dioxus::prelude::HttpError;

/// A verified Canopy session.
pub(crate) struct AuthenticatedSession(VerifiedSession);

impl AuthenticatedSession {
    pub(crate) fn tenant_id(&self) -> TenantId {
        self.0.tenant_id
    }

    pub(crate) fn user_id(&self) -> UserId {
        self.0.user_id
    }

    pub(crate) fn token_id(&self) -> uuid::Uuid {
        self.0.claims.token_id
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
    canopy_services::authn::AuthenticationServiceError::InvalidSessionToken.into()
}

#[cfg(test)]
pub(in crate::routes) mod tests {
    use axum::http::{HeaderValue, Request};
    use canopy_services::authn::{SessionTokenConfig, SessionTokenIssuer};
    use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
    use serde_json::{Value, json};

    use super::*;

    const PRIVATE_KEY: &[u8] =
        include_bytes!("../../../canopy-services/src/authn/testdata/session_private.pem");
    const PUBLIC_KEY: &[u8] =
        include_bytes!("../../../canopy-services/src/authn/testdata/session_public.pem");

    pub(in crate::routes) fn verifier() -> Arc<SessionTokenVerifier> {
        Arc::new(
            SessionTokenIssuer::new(
                SessionTokenConfig {
                    issuer: "https://canopy.example.com".into(),
                    audience: "canopy-web".into(),
                    key_id: "session-test".into(),
                    lifetime_seconds: 3600,
                },
                PRIVATE_KEY,
                PUBLIC_KEY,
            )
            .unwrap()
            .verifier(),
        )
    }

    pub(in crate::routes) fn claims() -> Value {
        let now = time::OffsetDateTime::now_utc().unix_timestamp();

        json!({"iss":"https://canopy.example.com","aud":"canopy-web","sub":"user:00000000-0000-0000-0000-000000000002",
            "iat":now,"exp":now+3600,"jti":uuid::Uuid::new_v4(),"tenant_id":"00000000-0000-0000-0000-000000000001",
            "identity_provider_issuer":"https://idp.example","auth_time":now-300})
    }

    pub(in crate::routes) fn token(claims: Value) -> String {
        let mut header = Header::new(Algorithm::EdDSA);
        header.typ = Some("canopy-session+jwt".into());
        header.kid = Some("session-test".into());

        encode(
            &header,
            &claims,
            &EncodingKey::from_ed_pem(PRIVATE_KEY).unwrap(),
        )
        .unwrap()
    }

    async fn extract(
        cookie: Option<&str>,
        authorization: Option<&str>,
        configured: bool,
    ) -> Result<AuthenticatedSession, AuthHttpError> {
        let (mut parts, _) = Request::new(()).into_parts();

        if configured {
            parts.extensions.insert(verifier());
        }
        if let Some(cookie) = cookie {
            parts.headers.insert(
                header::COOKIE,
                HeaderValue::from_str(&format!("__Host-canopy_session={cookie}")).unwrap(),
            );
        }
        if let Some(authorization) = authorization {
            parts.headers.insert(
                header::AUTHORIZATION,
                HeaderValue::from_str(authorization).unwrap(),
            );
        }

        AuthenticatedSession::from_request_parts(&mut parts, &()).await
    }

    #[tokio::test]
    async fn verified_cookie_and_bearer_tokens_provide_the_app_identity_and_tenant() {
        let token = token(claims());

        for bearer in [false, true] {
            let authorization = format!("Bearer {token}");
            let session = extract(
                (!bearer).then_some(token.as_str()),
                bearer.then_some(authorization.as_str()),
                true,
            )
            .await
            .unwrap();

            assert_eq!(
                session.tenant_id().to_string(),
                "00000000-0000-0000-0000-000000000001"
            );
            assert_eq!(
                session.user_id().to_string(),
                "00000000-0000-0000-0000-000000000002"
            );
        }
    }

    #[tokio::test]
    async fn missing_invalid_and_expired_sessions_are_unauthorized() {
        let mut expired = claims();
        expired["exp"] = json!(time::OffsetDateTime::now_utc().unix_timestamp() - 1);
        let expired = token(expired);

        for cookie in [None, Some("invalid-jwt"), Some(expired.as_str())] {
            let Err(error) = extract(cookie, None, true).await else {
                panic!("expected unauthorized");
            };

            let error = HttpError::from(error);
            assert_eq!(error.status, StatusCode::UNAUTHORIZED);
            assert_eq!(error.message.as_deref(), Some("Authentication is required"));
        }
    }

    #[tokio::test]
    async fn malformed_bearer_credentials_do_not_fall_back_to_a_valid_cookie() {
        let token = token(claims());

        for header in [
            "Basic credentials",
            "Bearer invalid",
            "Bearer ",
            "Bearer  extra-space",
        ] {
            let Err(error) = extract(Some(&token), Some(header), true).await else {
                panic!("expected unauthorized");
            };

            let error = HttpError::from(error);
            assert_eq!(error.status, StatusCode::UNAUTHORIZED);
        }
    }

    #[tokio::test]
    async fn missing_verifier_is_a_server_configuration_error() {
        let Err(error) = extract(None, None, false).await else {
            panic!("expected configuration error");
        };

        let error = HttpError::from(error);
        assert_eq!(error.status, StatusCode::INTERNAL_SERVER_ERROR);
    }

    #[tokio::test]
    async fn development_session_cookie_is_accepted_only_with_loopback_cookie_policy() {
        let token = token(claims());

        for development in [false, true] {
            let (mut parts, _) = Request::new(()).into_parts();
            parts.extensions.insert(verifier());

            if development {
                parts
                    .extensions
                    .insert(AuthCookies::for_origin(Some("http://localhost:3000"), true));
            }

            parts.headers.insert(
                header::COOKIE,
                HeaderValue::from_str(&format!("canopy_dev_session={token}")).unwrap(),
            );

            let result = AuthenticatedSession::from_request_parts(&mut parts, &()).await;

            if development {
                assert!(result.is_ok());
            } else {
                let error =
                    HttpError::from(result.err().expect("development cookie must be rejected"));

                assert_eq!(error.status, StatusCode::UNAUTHORIZED);
            }
        }
    }
}

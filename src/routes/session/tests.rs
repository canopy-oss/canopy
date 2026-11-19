use axum::http::{HeaderValue, Request};
use canopy_services::auth::{SessionTokenConfig, SessionTokenIssuer};
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use serde_json::{Value, json};

use super::*;

const PRIVATE_KEY: &[u8] =
    include_bytes!("../../../canopy-services/src/auth/testdata/session_private.pem");
const PUBLIC_KEY: &[u8] =
    include_bytes!("../../../canopy-services/src/auth/testdata/session_public.pem");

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
            let error = HttpError::from(result.err().expect("development cookie must be rejected"));

            assert_eq!(error.status, StatusCode::UNAUTHORIZED);
        }
    }
}

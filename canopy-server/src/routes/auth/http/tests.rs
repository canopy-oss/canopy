use canopy_server_repositories::{
    pending_login::PendingLoginRepositoryError, tenant::TenantRepositoryError,
    users::UserRepositoryError,
};
use serde_json::json;

use super::*;

fn login() -> TenantLogin {
    TenantLogin {
        authorization_url: "https://idp.example/authorize?state=random-state"
            .parse()
            .unwrap(),
        state: serde_json::from_value(json!("random-state")).unwrap(),
        browser_binding: serde_json::from_value(json!("private-binding")).unwrap(),
        expires_at: "2026-10-30T12:10:00Z".parse().unwrap(),
    }
}

#[test]
fn login_conversion_exposes_only_public_json_and_protects_the_binding_cookie() {
    let response = LoginHttpResponse::try_from((login(), AuthCookies::Secure)).unwrap();
    let body = serde_json::to_value(&response.body).unwrap();

    assert_eq!(
        body,
        json!({
            "authorization_url": "https://idp.example/authorize?state=random-state",
            "expires_at": "2026-10-30T12:10:00+00:00"
        })
    );

    let parsed: canopy_api_client::types::LoginResponse = serde_json::from_value(body).unwrap();

    assert_eq!(parsed.authorization_url, response.body.authorization_url);
    assert_eq!(parsed.expires_at, login().expires_at);

    let cookie = Cookie::parse(response.cookie.to_str().unwrap()).unwrap();

    assert_eq!(cookie.name(), "__Host-canopy_login_random-state");
    assert_eq!(cookie.value(), "private-binding");
    assert_eq!(cookie.http_only(), Some(true));
    assert_eq!(cookie.secure(), Some(true));
    assert_eq!(cookie.same_site(), Some(SameSite::Lax));
    assert_eq!(cookie.path(), Some("/"));
    assert_eq!(cookie.domain(), None);
    assert_eq!(
        cookie.expires_datetime().unwrap().unix_timestamp(),
        1793362200
    );
}

#[test]
fn invalid_cookie_headers_fail_with_a_safe_internal_error() {
    let mut login = login();
    login.browser_binding = serde_json::from_value(json!("private\r\nbinding")).unwrap();

    let Err(error) = LoginHttpResponse::try_from((login, AuthCookies::Secure)) else {
        panic!("expected invalid cookie header to fail");
    };

    assert_eq!(error.status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(error.message, "Login is unavailable");
}

#[test]
fn invalid_tenant_ids_convert_to_bad_request() {
    let error = uuid::Uuid::parse_str("invalid-tenant-id").unwrap_err();
    let error = ApiError::from(error);

    assert_eq!(error.status, StatusCode::BAD_REQUEST);
    assert_eq!(error.message, "Invalid tenant ID");
}

#[test]
fn service_errors_convert_to_http_statuses_and_safe_public_messages() {
    for (error, status, message) in [
        (
            AuthenticationServiceError::InvalidTenantSlug,
            StatusCode::BAD_REQUEST,
            "Invalid tenant slug",
        ),
        (
            AuthenticationServiceError::InvalidLoginTransaction,
            StatusCode::BAD_REQUEST,
            "Invalid or expired login",
        ),
        (
            AuthenticationServiceError::InvalidAuthorizationResponse,
            StatusCode::BAD_REQUEST,
            "Invalid or expired login",
        ),
        (
            AuthenticationServiceError::AuthorizationDenied,
            StatusCode::FORBIDDEN,
            "Authorization was declined",
        ),
        (
            AuthenticationServiceError::InvalidIdentityToken,
            StatusCode::UNAUTHORIZED,
            "Identity provider response was rejected",
        ),
        (
            AuthenticationServiceError::InvalidSessionToken,
            StatusCode::UNAUTHORIZED,
            "Authentication is required",
        ),
        (
            AuthenticationServiceError::ProviderTokenRequest,
            StatusCode::BAD_GATEWAY,
            "Identity provider is unavailable",
        ),
        (
            AuthenticationServiceError::SessionRepository(
                canopy_server_repositories::session::SessionRepositoryError::Storage(
                    anyhow::anyhow!("storage"),
                ),
            ),
            StatusCode::INTERNAL_SERVER_ERROR,
            "Login is unavailable",
        ),
        (
            AuthenticationServiceError::InvalidSessionConfiguration,
            StatusCode::INTERNAL_SERVER_ERROR,
            "Login is unavailable",
        ),
        (
            AuthenticationServiceError::TenantNotFound,
            StatusCode::NOT_FOUND,
            "Tenant was not found",
        ),
        (
            AuthenticationServiceError::TenantDisabled,
            StatusCode::FORBIDDEN,
            "Tenant authentication is disabled",
        ),
        (
            AuthenticationServiceError::InvalidOidcConfiguration,
            StatusCode::INTERNAL_SERVER_ERROR,
            "Login is unavailable",
        ),
        (
            AuthenticationServiceError::ProviderDiscovery,
            StatusCode::BAD_GATEWAY,
            "Identity provider is unavailable",
        ),
        (
            AuthenticationServiceError::UnsupportedProvider,
            StatusCode::INTERNAL_SERVER_ERROR,
            "Login is unavailable",
        ),
        (
            AuthenticationServiceError::InactiveUser,
            StatusCode::FORBIDDEN,
            "Login is not permitted",
        ),
        (
            AuthenticationServiceError::UnverifiedEmail,
            StatusCode::FORBIDDEN,
            "Login is not permitted",
        ),
        (
            AuthenticationServiceError::Repository(UserRepositoryError::EngineError(
                std::io::Error::other("private database credentials").into(),
            )),
            StatusCode::INTERNAL_SERVER_ERROR,
            "Login is unavailable",
        ),
        (
            AuthenticationServiceError::TenantRepository(TenantRepositoryError::EngineError(
                std::io::Error::other("private database credentials").into(),
            )),
            StatusCode::INTERNAL_SERVER_ERROR,
            "Login is unavailable",
        ),
        (
            AuthenticationServiceError::PendingLoginRepository(
                PendingLoginRepositoryError::EngineError(
                    std::io::Error::other("private database credentials").into(),
                ),
            ),
            StatusCode::INTERNAL_SERVER_ERROR,
            "Login is unavailable",
        ),
    ] {
        let error = ApiError::from(error);

        assert_eq!(error.status, status);
        assert_eq!(error.message, message);
    }
}

#[test]
fn callback_input_uses_the_tenant_query_and_only_the_cookie_for_its_state() {
    let state = "S".repeat(43);
    let query = CallbackQuery {
        tenant_id: uuid::Uuid::from_u128(1).to_string(),
        state: state.clone(),
        code: Some("code".into()),
        iss: Some("https://idp.example".into()),
        error: None,
    };
    let cookies = CookieJar::new()
        .add(Cookie::new(
            format!("__Host-canopy_login_{state}"),
            "B".repeat(43),
        ))
        .add(Cookie::new(
            format!("__Host-canopy_login_{}", "X".repeat(43)),
            "wrong-cookie",
        ));
    let input = CallbackHttpRequest::try_from((query, &cookies, AuthCookies::Secure)).unwrap();

    assert_eq!(
        input.tenant_id.to_string(),
        uuid::Uuid::from_u128(1).to_string()
    );
    assert_eq!(input.callback.state, state);
    assert_eq!(input.callback.browser_binding, Some("B".repeat(43)));
    assert_eq!(
        input.callback.issuer.as_deref(),
        Some("https://idp.example")
    );
    assert_eq!(input.callback.code.as_deref(), Some("code"));
}

#[test]
fn callback_output_redirects_locally_and_sets_and_clears_the_correct_cookies() {
    let state = "S".repeat(43);
    let session = LoginSession {
        tenant_slug: "acme".into(),
        token: "opaque-session-secret".into(),
        expires_at: "2026-10-30T12:10:00Z".parse().unwrap(),
        state: state.clone(),
        return_path: "/".into(),
    };
    let response = CallbackHttpResponse::try_from((session, AuthCookies::Secure))
        .unwrap()
        .0;

    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    assert_eq!(response.headers()[header::LOCATION], "/");
    let cookies: Vec<_> = response
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .map(|value| Cookie::parse(value.to_str().unwrap()).unwrap())
        .collect();

    assert_eq!(cookies.len(), 2);
    assert_eq!(cookies[0].name(), "__Secure-canopy_session");
    assert_eq!(cookies[0].value(), "opaque-session-secret");
    assert_eq!(cookies[0].path(), Some("/t/acme/"));
    assert_eq!(cookies[1].name(), format!("__Host-canopy_login_{state}"));
    assert_eq!(cookies[1].max_age(), Some(time::Duration::ZERO));
    assert_eq!(cookies[1].path(), Some("/"));

    for cookie in cookies {
        assert_eq!(cookie.http_only(), Some(true));
        assert_eq!(cookie.secure(), Some(true));
        assert_eq!(cookie.same_site(), Some(SameSite::Lax));
        assert!(cookie.domain().is_none());
    }
}

#[test]
fn callback_output_rejects_open_redirects_and_invalid_cookie_headers() {
    for (path, token) in [
        ("//attacker.example", "opaque"),
        ("https://attacker.example", "opaque"),
        ("/\\attacker.example", "opaque"),
        ("/", "invalid\r\nheader"),
    ] {
        let session = LoginSession {
            tenant_slug: "acme".into(),
            token: token.into(),
            expires_at: "2026-10-30T12:10:00Z".parse().unwrap(),
            state: "S".repeat(43),
            return_path: path.into(),
        };

        assert!(CallbackHttpResponse::try_from((session, AuthCookies::Secure)).is_err());
    }
}

#[test]
fn loopback_login_cookie_survives_the_callback_and_uses_matching_session_policy() {
    let policy = AuthCookies::for_origin(Some("http://localhost:3000"), true);
    let state = "S".repeat(43);
    let binding = "B".repeat(43);
    let mut login = login();
    login.state = serde_json::from_value(json!(state)).unwrap();
    login.browser_binding = serde_json::from_value(json!(binding)).unwrap();

    let response = LoginHttpResponse::try_from((login, policy)).unwrap();
    let cookie = Cookie::parse(response.cookie.to_str().unwrap().to_owned()).unwrap();

    assert_eq!(cookie.name(), format!("canopy_login_{state}"));
    assert_eq!(cookie.secure(), None);
    assert_eq!(cookie.http_only(), Some(true));
    assert_eq!(cookie.same_site(), Some(SameSite::Lax));
    assert_eq!(cookie.path(), Some("/"));
    assert_eq!(cookie.domain(), None);

    let query = CallbackQuery {
        tenant_id: uuid::Uuid::from_u128(1).to_string(),
        state: state.clone(),
        code: Some("code".into()),
        iss: Some("https://idp.example".into()),
        error: None,
    };

    let cookies = CookieJar::new().add(cookie);
    let input = CallbackHttpRequest::try_from((query, &cookies, policy)).unwrap();

    assert_eq!(input.callback.browser_binding, Some(binding));

    let session = LoginSession {
        tenant_slug: "acme".into(),
        token: "opaque-session-secret".into(),
        expires_at: "2026-10-30T12:10:00Z".parse().unwrap(),
        state: state.clone(),
        return_path: "/".into(),
    };

    let response = CallbackHttpResponse::try_from((session, policy)).unwrap().0;

    assert_eq!(response.status(), StatusCode::SEE_OTHER);

    let cookies: Vec<_> = response
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .map(|value| Cookie::parse(value.to_str().unwrap()).unwrap())
        .collect();

    assert_eq!(cookies.len(), 2);
    assert_eq!(cookies[0].name(), "canopy_session");
    assert_eq!(cookies[0].path(), Some("/t/acme/"));
    assert_eq!(cookies[1].name(), format!("canopy_login_{state}"));
    assert_eq!(cookies[1].max_age(), Some(time::Duration::ZERO));
    assert_eq!(cookies[1].path(), Some("/"));

    for cookie in cookies {
        assert_eq!(cookie.secure(), None);
        assert_eq!(cookie.http_only(), Some(true));
        assert_eq!(cookie.same_site(), Some(SameSite::Lax));
        assert_eq!(cookie.domain(), None);
    }
}

#[test]
fn callback_output_for_oauth_completion_never_sets_a_web_session_cookie() {
    let state = "S".repeat(43);
    let txn_id = Uuid::from_u128(1);

    let approved = CallbackHttpResponse::oauth_completion(
        &state,
        txn_id,
        OAuthLoginCompletion::Approved(canopy_services::authn::oauth::AuthorizationRedirect {
            location: "canopy://callback?code=abc&state=s1".into(),
        }),
        AuthCookies::Secure,
    )
    .unwrap()
    .0;

    assert_eq!(approved.status(), StatusCode::SEE_OTHER);

    assert_eq!(
        approved.headers()[header::LOCATION],
        "canopy://callback?code=abc&state=s1"
    );

    assert_eq!(approved.headers()[header::REFERRER_POLICY], "no-referrer");
    assert_eq!(approved.headers()[header::X_FRAME_OPTIONS], "DENY");

    let cookies: Vec<_> = approved
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .map(|value| Cookie::parse(value.to_str().unwrap()).unwrap())
        .collect();

    assert_eq!(cookies.len(), 2);
    assert_eq!(cookies[0].name(), format!("__Host-canopy_login_{state}"));
    assert_eq!(cookies[0].max_age(), Some(time::Duration::ZERO));
    assert_eq!(cookies[1].name(), format!("__Host-canopy_oauth_{txn_id}"));
    assert_eq!(cookies[1].max_age(), Some(time::Duration::ZERO));

    let requires_consent = CallbackHttpResponse::oauth_completion(
        &state,
        txn_id,
        OAuthLoginCompletion::RequiresConsent {
            transaction_id: txn_id,
        },
        AuthCookies::Secure,
    )
    .unwrap()
    .0;

    assert_eq!(requires_consent.status(), StatusCode::SEE_OTHER);

    assert_eq!(
        requires_consent.headers()[header::LOCATION],
        format!("/oauth/consent?txn={txn_id}")
    );

    let cookies: Vec<_> = requires_consent
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .map(|value| Cookie::parse(value.to_str().unwrap()).unwrap())
        .collect();

    assert_eq!(cookies.len(), 1);
    assert_eq!(cookies[0].name(), format!("__Host-canopy_login_{state}"));
    assert_eq!(cookies[0].max_age(), Some(time::Duration::ZERO));
}

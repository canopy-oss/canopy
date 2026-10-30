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
    let response = LoginHttpResponse::try_from(login()).unwrap();
    let body = serde_json::to_value(&response.body).unwrap();

    assert_eq!(
        body,
        json!({
            "authorization_url": "https://idp.example/authorize?state=random-state",
            "expires_at": "2026-10-30T12:10:00+00:00"
        })
    );
    assert_eq!(
        serde_json::from_value::<LoginResponse>(body).unwrap(),
        response.body
    );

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

    let Err(error) = LoginHttpResponse::try_from(login) else {
        panic!("expected invalid cookie header to fail");
    };
    let error = HttpError::from(error);

    assert_eq!(error.status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(error.message.as_deref(), Some("Login is unavailable"));
}

#[test]
fn invalid_tenant_ids_convert_to_bad_request() {
    let error = uuid::Uuid::parse_str("invalid-tenant-id").unwrap_err();
    let error = HttpError::from(AuthHttpError::from(error));

    assert_eq!(error.status, StatusCode::BAD_REQUEST);
    assert_eq!(error.message.as_deref(), Some("Invalid tenant ID"));
}

#[test]
fn service_errors_convert_to_http_statuses_and_safe_public_messages() {
    for (error, status, message) in [
        (
            AuthServiceError::TenantNotFound,
            StatusCode::NOT_FOUND,
            "Tenant was not found",
        ),
        (
            AuthServiceError::TenantDisabled,
            StatusCode::FORBIDDEN,
            "Tenant authentication is disabled",
        ),
        (
            AuthServiceError::InvalidOidcConfiguration,
            StatusCode::INTERNAL_SERVER_ERROR,
            "Login is unavailable",
        ),
        (
            AuthServiceError::ProviderDiscovery,
            StatusCode::BAD_GATEWAY,
            "Identity provider is unavailable",
        ),
        (
            AuthServiceError::UnsupportedProvider,
            StatusCode::INTERNAL_SERVER_ERROR,
            "Login is unavailable",
        ),
        (
            AuthServiceError::InactiveUser,
            StatusCode::FORBIDDEN,
            "Login is not permitted",
        ),
        (
            AuthServiceError::UnverifiedEmail,
            StatusCode::FORBIDDEN,
            "Login is not permitted",
        ),
        (
            AuthServiceError::Repository(UserRepositoryError::EngineError(
                std::io::Error::other("private database credentials").into(),
            )),
            StatusCode::INTERNAL_SERVER_ERROR,
            "Login is unavailable",
        ),
        (
            AuthServiceError::TenantRepository(TenantRepositoryError::EngineError(
                std::io::Error::other("private database credentials").into(),
            )),
            StatusCode::INTERNAL_SERVER_ERROR,
            "Login is unavailable",
        ),
        (
            AuthServiceError::PendingLoginRepository(PendingLoginRepositoryError::EngineError(
                std::io::Error::other("private database credentials").into(),
            )),
            StatusCode::INTERNAL_SERVER_ERROR,
            "Login is unavailable",
        ),
    ] {
        let error = HttpError::from(AuthHttpError::from(error));

        assert_eq!(error.status, status);
        assert_eq!(error.message.as_deref(), Some(message));
    }
}

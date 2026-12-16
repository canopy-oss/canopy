use axum::http::StatusCode;
use canopy_server_repositories::users::UserRepositoryError;
use canopy_services::user::UserServiceError;
use serde_json::json;

use super::*;

#[test]
fn profile_conversion_only_exposes_the_public_fields() {
    let response = UserProfile::from(canopy_services::user::UserProfile {
        user_id: uuid::Uuid::from_u128(2).into(),
        kind: canopy_server_repositories::users::UserKind::Human,
        role: canopy_services::user::UserRole::Admin,
        display_name: "Alice".into(),
        email: Some("alice@example.com".into()),
        email_verified: true,
        avatar_url: None,
    });

    assert_eq!(
        serde_json::to_value(response).unwrap(),
        json!({"user_id":"00000000-0000-0000-0000-000000000002","kind":"human","role":"admin","display_name":"Alice","email":"alice@example.com","email_verified":true})
    );
}

#[test]
fn user_errors_map_to_http_statuses_without_leaking_repository_errors() {
    for (error, status, message) in [
        (
            UserServiceError::NotFound,
            StatusCode::UNAUTHORIZED,
            "Authentication is required",
        ),
        (
            UserServiceError::InactiveUser,
            StatusCode::FORBIDDEN,
            "User is inactive",
        ),
        (
            UserServiceError::Repository(UserRepositoryError::EngineError(
                std::io::Error::other("private credentials").into(),
            )),
            StatusCode::INTERNAL_SERVER_ERROR,
            "",
        ),
    ] {
        let error = ApiError::from(error);

        assert_eq!(error.status, status);
        assert_eq!(error.message, message);
    }
}

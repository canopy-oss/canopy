use axum::http::StatusCode;
use canopy_services::user::{PublicUserProfile, UserServiceError};
use dioxus::prelude::HttpError;

use super::CurrentUserResponse;

#[cfg(test)]
mod tests;

impl From<PublicUserProfile> for CurrentUserResponse {
    fn from(profile: PublicUserProfile) -> Self {
        Self {
            user_id: profile.user_id.to_string(),
            display_name: profile.display_name,
            email: profile.email,
            email_verified: profile.email_verified,
            avatar_url: profile.avatar_url,
        }
    }
}

pub(super) struct UserHttpError(HttpError);

impl From<UserServiceError> for UserHttpError {
    fn from(error: UserServiceError) -> Self {
        let (status, message) = match error {
            UserServiceError::NotFound => (StatusCode::UNAUTHORIZED, "Authentication is required"),
            UserServiceError::InactiveUser => (StatusCode::FORBIDDEN, "User is inactive"),
            UserServiceError::Repository(error) => {
                tracing::error!(%error,"failed to read the current user");

                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "User profile is unavailable",
                )
            }
        };

        Self(HttpError::new(status, message))
    }
}

impl From<UserHttpError> for HttpError {
    fn from(error: UserHttpError) -> Self {
        error.0
    }
}

use std::sync::Arc;

use canopy_server_repositories::users::{
    User, UserId, UserKind, UserRepository, UserRepositoryError, UserStatus,
};

pub use canopy_server_repositories::users::UserRole;

#[cfg(test)]
mod tests;

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct UserProfile {
    pub user_id: UserId,
    pub kind: UserKind,
    pub role: UserRole,
    pub display_name: String,
    pub email: Option<String>,
    pub email_verified: bool,
    pub avatar_url: Option<String>,
}

impl From<User> for UserProfile {
    fn from(user: User) -> Self {
        let email = user.email().map(str::to_owned);

        Self {
            user_id: user.id,
            kind: user.kind,
            role: user.role,
            display_name: user.profile.display_name,
            email,
            email_verified: user.profile.email_verified,
            avatar_url: user.profile.avatar_url,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum UserServiceError {
    #[error("user was not found")]
    NotFound,
    #[error("user is inactive")]
    InactiveUser,
    #[error(transparent)]
    Repository(#[from] UserRepositoryError),
}

pub struct UserService {
    user_repository: Arc<dyn UserRepository>,
}

impl UserService {
    pub fn new(user_repository: Arc<dyn UserRepository>) -> Self {
        Self { user_repository }
    }

    /// Read only the authenticated user's current profile within the verified tenant.
    pub async fn get_profile(
        &self,
        principal: &crate::authn::AuthenticatedPrincipal,
    ) -> Result<UserProfile, UserServiceError> {
        let tenant_id = principal.tenant_id;
        let user_id = principal.user_id;

        let user = self
            .user_repository
            .get(tenant_id, user_id)
            .await?
            .ok_or(UserServiceError::NotFound)?;

        // TODO: Move this check up where we decide this at the API validation layer not here
        if user.status != UserStatus::Active {
            return Err(UserServiceError::InactiveUser);
        }

        Ok(user.into())
    }
}

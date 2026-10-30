use std::sync::Arc;

use canopy_server_repositories::{
    tenant::TenantId,
    users::{UserId, UserRepository, UserRepositoryError, UserStatus},
};

#[cfg(test)]
mod tests;

#[derive(Clone, Debug, PartialEq)]
pub struct PublicUserProfile {
    pub user_id: UserId,
    pub display_name: String,
    pub email: String,
    pub email_verified: bool,
    pub avatar_url: Option<String>,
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

    /// Read only the authenticated user's current public profile within the verified tenant.
    pub async fn get_public_profile(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
    ) -> Result<PublicUserProfile, UserServiceError> {
        let user = self
            .user_repository
            .get(tenant_id, user_id)
            .await?
            .ok_or(UserServiceError::NotFound)?;

        if user.status != UserStatus::Active {
            return Err(UserServiceError::InactiveUser);
        }

        Ok(PublicUserProfile {
            user_id: user.id,
            display_name: user.profile.display_name,
            email: user.profile.email,
            email_verified: user.profile.email_verified,
            avatar_url: user.profile.avatar_url,
        })
    }
}

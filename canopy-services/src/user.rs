use std::{collections::BTreeSet, num::NonZeroU16, sync::Arc};

use canopy_protocol::{AcpSessionId, ApiTokenId, Scope, TenantId};
use canopy_server_repositories::users::{
    ApiToken, User, UserDetails, UserId, UserQuery, UserRepository, UserRepositoryError,
};
use chrono::{DateTime, Utc};
use uuid::Uuid;
use zeroize::{Zeroize, ZeroizeOnDrop};

pub use canopy_server_repositories::users::{UserKind, UserRole, UserStatus};

use crate::{
    authn::{
        API_TOKEN_PREFIX, AccountVerifier, AccountVerifierError, AuthenticatedPrincipal,
        AuthenticationContext,
    },
    object_storage::{ObjectStorage, ObjectStorageError, ObjectStream},
    token::{SecretToken, TokenFactory},
};

mod api_token_name;
mod profile_image_key;
mod profile_image_media_type;
mod profile_storage;
#[cfg(test)]
mod tests;

pub use api_token_name::{ApiTokenName, InvalidApiTokenName};
pub(crate) use profile_image_key::UserProfileImageKey;
pub use profile_image_media_type::{InvalidProfileImageMediaType, ProfileImageMediaType};
pub use profile_storage::{UserProfileStorage, UserProfileStorageConfig};

/// Maximum number of user IDs accepted in a single batch lookup.
pub const MAX_USER_BATCH_SIZE: usize = 100;

/// Maximum byte size accepted when storing or serving a user profile image.
pub const MAX_PROFILE_IMAGE_BYTES: u64 = 5 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct UserProfile {
    pub user_id: UserId,
    pub kind: UserKind,
    pub role: UserRole,
    pub status: UserStatus,
    pub display_name: String,
    pub email: Option<String>,
    pub description: Option<String>,
}

impl From<User> for UserProfile {
    fn from(user: User) -> Self {
        let kind = user.kind();

        let (email, description) = match user.details {
            UserDetails::Human(details) => (Some(details.email), None),
            UserDetails::ServiceAccount(details) => (None, details.description),
            UserDetails::Agent(details) => (None, details.description),
        };

        Self {
            user_id: user.id,
            kind,
            role: user.role,
            status: user.status,
            display_name: user.display_name,
            email,
            description,
        }
    }
}

/// Input parameters for minting an API token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateApiToken {
    pub name: ApiTokenName,
    pub scopes: BTreeSet<Scope>,
    pub expires_at: Option<DateTime<Utc>>,
}

/// Non-secret metadata describing an issued API token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiTokenSummary {
    pub id: ApiTokenId,
    pub name: String,
    pub token_prefix: String,
    pub scopes: Vec<Scope>,
    pub expires_at: Option<DateTime<Utc>>,
    pub revoked_at: Option<DateTime<Utc>>,
    pub last_used_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub created_by: Option<UserId>,
}

impl From<ApiToken> for ApiTokenSummary {
    fn from(value: ApiToken) -> Self {
        Self {
            id: value.id,
            name: value.name,
            token_prefix: value.token_prefix,
            scopes: value.scopes,
            expires_at: value.expires_at,
            revoked_at: value.revoked_at,
            last_used_at: value.last_used_at,
            created_at: value.created_at,
            created_by: value.created_by,
        }
    }
}

/// Newly created API token including its one-time plaintext secret.
#[derive(Clone, PartialEq, Eq, Zeroize, ZeroizeOnDrop)]
pub struct IssuedApiToken {
    #[zeroize(skip)]
    pub summary: ApiTokenSummary,
    pub token: SecretToken,
}

impl std::fmt::Debug for IssuedApiToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IssuedApiToken")
            .field("summary", &self.summary)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum UserServiceError {
    #[error("user was not found")]
    NotFound,
    #[error("user is inactive")]
    InactiveUser,
    #[error("session authentication is required")]
    SessionRequired,
    #[error("at least one valid scope is required")]
    EmptyScopes,
    #[error("requested scopes exceed account role")]
    ForbiddenScope,
    #[error("token expiration must be in the future")]
    InvalidExpiration,
    #[error("api token was not found")]
    TokenNotFound,
    #[error("batch size exceeds maximum of {MAX_USER_BATCH_SIZE}")]
    BatchTooLarge,
    #[error("unsupported profile image media type")]
    InvalidImageMediaType,
    #[error("internal user error: {0}")]
    Internal(#[source] anyhow::Error),
}

impl From<UserRepositoryError> for UserServiceError {
    fn from(error: UserRepositoryError) -> Self {
        Self::Internal(error.into())
    }
}

impl From<AccountVerifierError> for UserServiceError {
    fn from(error: AccountVerifierError) -> Self {
        Self::Internal(error.into())
    }
}

impl From<ObjectStorageError> for UserServiceError {
    fn from(error: ObjectStorageError) -> Self {
        Self::Internal(error.into())
    }
}

pub struct UserService {
    user_repository: Arc<dyn UserRepository>,
    accounts: AccountVerifier,
    tokens: Arc<dyn TokenFactory>,
    profile_storage: Arc<dyn ObjectStorage>,
}

impl UserService {
    pub fn new(
        user_repository: Arc<dyn UserRepository>,
        accounts: AccountVerifier,
        tokens: Arc<dyn TokenFactory>,
        profile_storage: Arc<dyn ObjectStorage>,
    ) -> Self {
        Self {
            user_repository,
            accounts,
            tokens,
            profile_storage,
        }
    }

    /// Opens a streaming read of the stored profile image for `user_id` within `tenant_id`.
    #[tracing::instrument(skip_all, level = "debug", fields(%tenant_id, %user_id))]
    pub async fn get_profile_image(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
    ) -> Result<Option<ObjectStream>, UserServiceError> {
        let key = UserProfileImageKey::new(tenant_id, user_id).into();

        Ok(self.profile_storage.get(&key).await?)
    }

    /// Streams a profile image into storage for `user_id` within `tenant_id`, overwriting any existing image.
    #[tracing::instrument(skip_all, level = "debug", fields(%tenant_id, %user_id))]
    pub async fn put_profile_image(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
        mut image: ObjectStream,
    ) -> Result<(), UserServiceError> {
        let media_type = ProfileImageMediaType::try_from(image.content_type.as_str())
            .map_err(|_| UserServiceError::InvalidImageMediaType)?;

        image.content_type = media_type.into();

        let key = UserProfileImageKey::new(tenant_id, user_id).into();

        Ok(self
            .profile_storage
            .put(&key, image.with_max_bytes(MAX_PROFILE_IMAGE_BYTES))
            .await?)
    }

    /// Reads the authenticated user's current profile within the verified tenant.
    #[tracing::instrument(
        skip_all,
        fields(tenant_id = %principal.tenant_id, user_id = %principal.user_id)
    )]
    pub async fn get_profile(
        &self,
        principal: &AuthenticatedPrincipal,
    ) -> Result<UserProfile, UserServiceError> {
        let tenant_id = principal.tenant_id;
        let user_id = principal.user_id;

        let user = self
            .user_repository
            .get(tenant_id, user_id)
            .await?
            .ok_or(UserServiceError::NotFound)?;

        if user.status != UserStatus::Active {
            return Err(UserServiceError::InactiveUser);
        }

        Ok(user.into())
    }

    /// Reads one user profile by ID within the authenticated tenant.
    #[tracing::instrument(
        skip_all,
        fields(tenant_id = %principal.tenant_id, target_user_id = %user_id)
    )]
    pub async fn get_user(
        &self,
        principal: &AuthenticatedPrincipal,
        user_id: UserId,
    ) -> Result<Option<UserProfile>, UserServiceError> {
        let user = self
            .user_repository
            .get(principal.tenant_id, user_id)
            .await?;

        Ok(user.map(Into::into))
    }

    /// Opens a streaming read of one user's profile photo within the authenticated tenant.
    #[tracing::instrument(
        skip_all,
        level = "debug",
        fields(tenant_id = %principal.tenant_id, target_user_id = %user_id)
    )]
    pub async fn get_user_photo(
        &self,
        principal: &AuthenticatedPrincipal,
        user_id: UserId,
    ) -> Result<Option<ObjectStream>, UserServiceError> {
        if self
            .user_repository
            .get(principal.tenant_id, user_id)
            .await?
            .is_none()
        {
            return Ok(None);
        }

        let Some(mut image) = self.get_profile_image(principal.tenant_id, user_id).await? else {
            return Ok(None);
        };

        let media_type = ProfileImageMediaType::try_from(image.content_type.as_str())
            .map_err(|error| UserServiceError::Internal(error.into()))?;

        if image
            .content_length
            .is_some_and(|len| len > MAX_PROFILE_IMAGE_BYTES)
        {
            return Err(UserServiceError::Internal(anyhow::anyhow!(
                "stored profile image exceeds maximum size"
            )));
        }

        image.content_type = media_type.into();

        Ok(Some(image.with_max_bytes(MAX_PROFILE_IMAGE_BYTES)))
    }

    /// Reads profiles for a batch of user IDs within the authenticated tenant.
    #[tracing::instrument(
        skip_all,
        fields(tenant_id = %principal.tenant_id, count = ids.len())
    )]
    pub async fn get_users(
        &self,
        principal: &AuthenticatedPrincipal,
        ids: &BTreeSet<UserId>,
    ) -> Result<Vec<UserProfile>, UserServiceError> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }

        if ids.len() > MAX_USER_BATCH_SIZE {
            return Err(UserServiceError::BatchTooLarge);
        }

        let unique: Vec<UserId> = ids.iter().copied().collect();

        let limit = NonZeroU16::new(u16::try_from(unique.len()).unwrap_or(u16::MAX))
            .expect("unique is non-empty");

        let page = self
            .user_repository
            .query(
                principal.tenant_id,
                UserQuery {
                    ids: Some(unique),
                    membership: None,
                    search: None,
                    kinds: Vec::new(),
                    include_inactive: true,
                    after: None,
                    limit,
                },
            )
            .await?;

        Ok(page.users.into_iter().map(Into::into).collect())
    }

    /// Creates a personal access token for an interactive human session.
    #[tracing::instrument(
        skip_all,
        fields(tenant_id = %principal.tenant_id, user_id = %principal.user_id)
    )]
    pub async fn create_personal_token(
        &self,
        principal: &AuthenticatedPrincipal,
        request: CreateApiToken,
    ) -> Result<IssuedApiToken, UserServiceError> {
        let user = self.verify_human_session(principal).await?;

        self.issue_api_token_for_user(
            principal.tenant_id,
            &user,
            Some(principal.user_id),
            None,
            request,
        )
        .await
    }

    /// Lists personal access tokens owned by the interactive human session user.
    #[tracing::instrument(
        skip_all,
        fields(tenant_id = %principal.tenant_id, user_id = %principal.user_id)
    )]
    pub async fn list_personal_tokens(
        &self,
        principal: &AuthenticatedPrincipal,
    ) -> Result<Vec<ApiTokenSummary>, UserServiceError> {
        self.verify_human_session(principal).await?;

        self.list_api_tokens_for_user(principal.tenant_id, principal.user_id)
            .await
    }

    /// Revokes one personal access token owned by the interactive human session user.
    #[tracing::instrument(
        skip_all,
        fields(tenant_id = %principal.tenant_id, user_id = %principal.user_id, %token_id)
    )]
    pub async fn revoke_personal_token(
        &self,
        principal: &AuthenticatedPrincipal,
        token_id: ApiTokenId,
    ) -> Result<(), UserServiceError> {
        self.verify_human_session(principal).await?;

        self.revoke_api_token_for_user(principal.tenant_id, principal.user_id, token_id)
            .await
    }

    /// Issues an API token bound to `target_user`, validating status and scopes against `target_user.role`.
    pub(crate) async fn issue_api_token_for_user(
        &self,
        tenant_id: TenantId,
        target_user: &User,
        created_by: Option<UserId>,
        acp_session_id: Option<AcpSessionId>,
        request: CreateApiToken,
    ) -> Result<IssuedApiToken, UserServiceError> {
        if target_user.status != UserStatus::Active {
            return Err(UserServiceError::InactiveUser);
        }

        if request.scopes.is_empty() {
            return Err(UserServiceError::EmptyScopes);
        }

        let requires_manager = request
            .scopes
            .iter()
            .copied()
            .any(Scope::requires_management_role);

        if requires_manager && !matches!(target_user.role, UserRole::Admin | UserRole::Owner) {
            return Err(UserServiceError::ForbiddenScope);
        }

        let now = Utc::now();

        if let Some(expires_at) = request.expires_at
            && expires_at <= now
        {
            return Err(UserServiceError::InvalidExpiration);
        }

        let (token, public_token) = self.tokens.generate(API_TOKEN_PREFIX);

        let record = ApiToken {
            id: Uuid::new_v4().into(),
            tenant_id,
            user_id: target_user.id,
            name: request.name.into(),
            token_prefix: public_token.prefix,
            token_hash: public_token.hash,
            scopes: request.scopes.into_iter().collect(),
            expires_at: request.expires_at,
            revoked_at: None,
            last_used_at: None,
            created_at: now,
            created_by,
            acp_session_id,
        };

        let created = self.user_repository.create_api_token(record).await?;

        tracing::info!(
            %tenant_id,
            user_id = %target_user.id,
            token_id = %created.id,
            "issued API token"
        );

        Ok(IssuedApiToken {
            summary: created.into(),
            token,
        })
    }

    /// Lists API tokens owned by `user_id` within `tenant_id`.
    pub(crate) async fn list_api_tokens_for_user(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
    ) -> Result<Vec<ApiTokenSummary>, UserServiceError> {
        let records = self
            .user_repository
            .list_api_tokens(tenant_id, user_id)
            .await?;

        Ok(records.into_iter().map(Into::into).collect())
    }

    /// Revokes one API token owned by `user_id` within `tenant_id`.
    pub(crate) async fn revoke_api_token_for_user(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
        token_id: ApiTokenId,
    ) -> Result<(), UserServiceError> {
        let revoked = self
            .user_repository
            .revoke_api_token(tenant_id, user_id, token_id, Utc::now())
            .await?;

        if !revoked {
            return Err(UserServiceError::TokenNotFound);
        }

        tracing::info!(%tenant_id, %user_id, %token_id, "revoked API token");

        Ok(())
    }

    async fn verify_human_session(
        &self,
        principal: &AuthenticatedPrincipal,
    ) -> Result<User, UserServiceError> {
        Self::require_session(principal)?;

        let account = self
            .accounts
            .verify(principal.tenant_id, principal.user_id)
            .await?
            .ok_or(UserServiceError::InactiveUser)?;

        if !account.user.is_human() {
            return Err(UserServiceError::InactiveUser);
        }

        Ok(account.user)
    }

    fn require_session(principal: &AuthenticatedPrincipal) -> Result<(), UserServiceError> {
        match principal.authentication {
            AuthenticationContext::Session { .. } => Ok(()),
            _ => Err(UserServiceError::SessionRequired),
        }
    }
}

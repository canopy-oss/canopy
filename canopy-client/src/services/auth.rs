use std::sync::Arc;

mod access_token;
mod origin;
mod profile_name;
mod tenant_base_url;
mod tokens;

#[cfg(test)]
mod tests;

pub use access_token::{AccessToken, InvalidAccessToken};
pub use origin::{InvalidServerOrigin, ServerOrigin};
pub use profile_name::{InvalidProfileName, ProfileName};
pub use tenant_base_url::{InvalidTenantSlug, TenantBaseUrl};
#[cfg(any(test, feature = "mock"))]
pub use tokens::MockTokenProvider;
pub use tokens::{RefreshingTokenProvider, StaticTokenProvider, TokenError, TokenProvider};

use crate::services::{
    credentials::{CredentialStore, CredentialStoreError},
    oauth::{AuthorizeOptions, OAuthClient, OAuthError},
    profiles::{Profile, ProfileStore, ProfileStoreError},
};

/// Errors returned by [`LoginService`].
#[derive(Debug, thiserror::Error)]
pub enum LoginError {
    #[error(transparent)]
    Profiles(#[from] ProfileStoreError),
    #[error("profile '{0}' is signed in to a different server, sign out or choose another profile")]
    ServerConflict(ProfileName),
    #[error(transparent)]
    Credentials(#[from] CredentialStoreError),
    #[error(transparent)]
    OAuth(#[from] OAuthError),
}

/// Interactive login service that authorizes a profile, stores its credentials, and saves its [`Profile`].
pub struct LoginService {
    profiles: Arc<dyn ProfileStore>,
    credentials: Arc<dyn CredentialStore>,
    oauth: Arc<dyn OAuthClient>,
}

impl LoginService {
    pub fn new(
        profiles: Arc<dyn ProfileStore>,
        credentials: Arc<dyn CredentialStore>,
        oauth: Arc<dyn OAuthClient>,
    ) -> Self {
        Self {
            profiles,
            credentials,
            oauth,
        }
    }

    fn check_server_conflict(
        &self,
        name: &ProfileName,
        origin: &ServerOrigin,
    ) -> Result<(), LoginError> {
        if let Some(existing) = self.profiles.get(name)?
            && &existing.server != origin
        {
            match self.credentials.load(name, &existing.server) {
                Ok(_) => return Err(LoginError::ServerConflict(name.clone())),
                Err(CredentialStoreError::Missing) => {}
                Err(err) => return Err(err.into()),
            }
        }

        Ok(())
    }

    /// Runs interactive OAuth for `name` against `origin`, persists credentials and profile, and returns the saved [`Profile`].
    pub async fn login(
        &self,
        name: &ProfileName,
        origin: &ServerOrigin,
        label: Option<String>,
        options: AuthorizeOptions,
    ) -> Result<Profile, LoginError> {
        self.check_server_conflict(name, origin)?;

        let credentials = self.oauth.authorize(origin, options).await?;

        self.check_server_conflict(name, origin)?;

        let profile = Profile {
            name: name.clone(),
            server: origin.clone(),
            label,
        };

        self.credentials.save(name, origin, &credentials)?;
        self.profiles.upsert(&profile)?;

        Ok(profile)
    }
}

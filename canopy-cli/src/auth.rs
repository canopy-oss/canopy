use std::{
    collections::BTreeMap,
    sync::Arc,
    time::{Duration, SystemTime},
};

use anyhow::Context;
use async_trait::async_trait;
use reqwest::header::{AUTHORIZATION, HeaderMap};

pub mod access_token;
mod api_credential;
pub mod config;
pub mod file_credentials;
pub mod keyring;
pub mod oauth;
pub mod origin;
pub mod profile;

#[cfg(test)]
mod tests;

pub use access_token::AccessToken;
use api_credential::ApiCredential;
pub use origin::ServerOrigin;
pub use profile::ProfileName;

#[derive(Default, Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Profiles {
    pub active_profile: ProfileName,
    pub profiles: BTreeMap<ProfileName, Profile>,
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub server: ServerOrigin,
}

impl Profiles {
    fn selected(
        &self,
        requested: Option<&ProfileName>,
    ) -> Result<(ProfileName, ServerOrigin), AuthError> {
        let name = requested.unwrap_or(&self.active_profile);

        let profile = self
            .profiles
            .get(name)
            .ok_or_else(|| AuthError::UnknownProfile(name.clone()))?;

        Ok((name.clone(), profile.server.clone()))
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("CLI configuration failed: {0}")]
    Storage(#[from] anyhow::Error),
}

#[cfg_attr(any(test, feature = "mock"), mockall::automock)]
pub trait ProfileStore: Send + Sync {
    fn lock(&self) -> Result<Box<dyn Send>, ConfigError>;

    fn read(&self) -> Result<Profiles, ConfigError>;

    fn write(&self, profiles: &Profiles) -> Result<(), ConfigError>;
}

#[derive(serde::Serialize, serde::Deserialize)]
pub struct Credentials {
    access_token: AccessToken,
    refresh_token: String,
    expires_at: SystemTime,
}

#[derive(Debug, thiserror::Error)]
pub enum CredentialError {
    #[error("not signed in, run canopy auth login --server <origin>")]
    Missing,
    #[error("credential store failed: {0}")]
    Storage(#[from] anyhow::Error),
}

#[derive(Debug, thiserror::Error)]
pub enum OAuthError {
    #[error("OAuth request failed: {0}")]
    Protocol(#[from] anyhow::Error),
}

#[derive(Debug, thiserror::Error)]
pub enum AuthError {
    #[error(transparent)]
    Config(#[from] ConfigError),
    #[error("unknown profile '{0}', run canopy auth login --profile {0} --server <origin>")]
    UnknownProfile(ProfileName),
    #[error("profile '{0}' is signed in to a different server, sign out or choose another profile")]
    ServerConflict(ProfileName),
    #[error(transparent)]
    Credentials(#[from] CredentialError),
    #[error(transparent)]
    OAuth(#[from] OAuthError),
    #[error("could not configure API client: {0}")]
    Client(#[from] anyhow::Error),
}

#[cfg_attr(any(test, feature = "mock"), mockall::automock)]
pub trait CredentialStore: Send + Sync {
    fn load(
        &self,
        name: &ProfileName,
        origin: &ServerOrigin,
    ) -> Result<Credentials, CredentialError>;

    fn save(
        &self,
        name: &ProfileName,
        origin: &ServerOrigin,
        credentials: &Credentials,
    ) -> Result<(), CredentialError>;

    fn clear(&self, name: &ProfileName, origin: &ServerOrigin) -> Result<(), CredentialError>;
}

#[cfg_attr(any(test, feature = "mock"), mockall::automock)]
#[async_trait]
pub trait OAuthClient: Send + Sync {
    async fn authorize(
        &self,
        origin: &ServerOrigin,
        no_browser: bool,
        admin: bool,
    ) -> Result<Credentials, OAuthError>;

    async fn refresh(&self, origin: &ServerOrigin, token: &str) -> Result<Credentials, OAuthError>;

    async fn revoke(
        &self,
        origin: &ServerOrigin,
        credentials: &Credentials,
    ) -> Result<(), OAuthError>;
}

pub struct AuthService {
    profiles: Arc<dyn ProfileStore>,
    store: Arc<dyn CredentialStore>,
    oauth: Arc<dyn OAuthClient>,
}

impl AuthService {
    pub fn new(
        profiles: Arc<dyn ProfileStore>,
        store: Arc<dyn CredentialStore>,
        oauth: Arc<dyn OAuthClient>,
    ) -> Self {
        Self {
            profiles,
            store,
            oauth,
        }
    }

    pub fn profiles(&self) -> Result<Profiles, AuthError> {
        Ok(self.profiles.read()?)
    }

    pub fn select(&self, name: ProfileName) -> Result<(), AuthError> {
        let _guard = self.profiles.lock()?;
        let mut config = self.profiles.read()?;

        config.selected(Some(&name))?;
        config.active_profile = name;

        self.profiles.write(&config)?;

        Ok(())
    }

    fn check_server(
        &self,
        config: &Profiles,
        name: &ProfileName,
        origin: &ServerOrigin,
    ) -> Result<(), AuthError> {
        if let Some(profile) = config.profiles.get(name)
            && &profile.server != origin
        {
            match self.store.load(name, &profile.server) {
                Ok(_) => return Err(AuthError::ServerConflict(name.clone())),
                Err(CredentialError::Missing) => {}
                Err(e) => return Err(e.into()),
            }
        }

        Ok(())
    }

    pub async fn login(
        &self,
        requested: Option<ProfileName>,
        origin: &ServerOrigin,
        no_browser: bool,
        admin: bool,
    ) -> Result<(), AuthError> {
        let config = self.profiles.read()?;
        let name = requested.unwrap_or_else(|| config.active_profile.clone());

        self.check_server(&config, &name, origin)?;

        let credentials = self.oauth.authorize(origin, no_browser, admin).await?;
        let _guard = self.profiles.lock()?;
        let mut config = self.profiles.read()?;

        self.check_server(&config, &name, origin)?;

        if config.profiles.is_empty() {
            config.active_profile = name.clone();
        }

        config.profiles.insert(
            name.clone(),
            Profile {
                server: origin.clone(),
            },
        );

        self.store.save(&name, origin, &credentials)?;
        self.profiles.write(&config)?;

        Ok(())
    }

    pub async fn api_client(
        &self,
        requested: Option<&ProfileName>,
    ) -> Result<canopy_api_client::Client, AuthError> {
        let credential = match ApiCredential::from_env()? {
            Some(credential) => credential,
            None => self.profile_credential(requested).await?,
        };

        let authorization = credential
            .token
            .authorization()
            .map_err(anyhow::Error::from)?;

        let mut headers = HeaderMap::new();
        headers.insert(AUTHORIZATION, authorization);

        let http = reqwest::Client::builder()
            .default_headers(headers)
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(30))
            .build()
            .context("build HTTP client")?;

        Ok(canopy_api_client::Client::new_with_client(
            credential.origin.as_str(),
            http,
        ))
    }

    async fn profile_credential(
        &self,
        requested: Option<&ProfileName>,
    ) -> Result<ApiCredential, AuthError> {
        let _guard = self.profiles.lock()?;
        let (name, origin) = self.profiles.read()?.selected(requested)?;
        let mut credentials = self.store.load(&name, &origin)?;

        if credentials.expires_at <= SystemTime::now() + Duration::from_secs(60) {
            credentials = self
                .oauth
                .refresh(&origin, &credentials.refresh_token)
                .await?;

            self.store.save(&name, &origin, &credentials)?;
        }

        Ok(ApiCredential {
            origin,
            token: credentials.access_token,
        })
    }

    pub async fn logout(&self, requested: Option<&ProfileName>) -> Result<(), AuthError> {
        let _guard = self.profiles.lock()?;
        let (name, origin) = self.profiles.read()?.selected(requested)?;
        let credentials = self.store.load(&name, &origin)?;

        self.oauth.revoke(&origin, &credentials).await?;
        self.store.clear(&name, &origin)?;

        Ok(())
    }
}

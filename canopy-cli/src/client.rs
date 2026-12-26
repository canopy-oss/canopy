use std::{ops::Deref, path::PathBuf, sync::Arc};

use canopy_client::{
    AccessToken, AuthorizeOptions, CLI_CLIENT_ID, CanopyClient, ClientError, CredentialStore,
    LoginError, LoginService, OAuthClient, Profile, ProfileName, ProfileStore, ProfileStoreError,
    RefreshingTokenProvider, ServerOrigin, StandardOAuthClient, StaticTokenProvider, TokenProvider,
    services::{
        credentials::{file::FileCredentialStore, keyring::KeyringCredentialStore},
        oauth::desktop::LoopbackOAuthBrowser,
        profiles::file::FileProfileStore,
    },
};
use canopy_host_nsh::HostController;

/// Resolves the CLI configuration directory from `CANOPY_CLI_CONFIG_DIR` or `<config_dir>/canopy/cli`.
pub fn default_config_dir() -> Option<PathBuf> {
    std::env::var_os("CANOPY_CLI_CONFIG_DIR")
        .map(PathBuf::from)
        .or_else(|| dirs::config_dir().map(|path| path.join("canopy").join("cli")))
}

/// Credential storage backend selected by `CANOPY_CLI_CREDENTIAL_STORE`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CredentialStoreKind {
    File,
    Keyring,
}

impl std::str::FromStr for CredentialStoreKind {
    type Err = anyhow::Error;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "file" => Ok(Self::File),
            "keyring" => Ok(Self::Keyring),
            other => anyhow::bail!(
                "unsupported credential store '{other}' (expected 'file' or 'keyring')"
            ),
        }
    }
}

impl CredentialStoreKind {
    pub fn from_env(env_var: &str, default: Self) -> anyhow::Result<Self> {
        match std::env::var(env_var) {
            Ok(value) => value.parse(),
            Err(std::env::VarError::NotPresent) => Ok(default),
            Err(_) => anyhow::bail!("invalid {env_var}"),
        }
    }

    pub fn build_store(
        self,
        config_dir: Option<PathBuf>,
        keyring_service: &str,
    ) -> Arc<dyn CredentialStore> {
        match self {
            Self::File => Arc::new(FileCredentialStore::new(config_dir)),
            Self::Keyring => Arc::new(KeyringCredentialStore::for_service(keyring_service)),
        }
    }
}

/// Errors returned when constructing a [`CliClient`].
#[derive(Debug, thiserror::Error)]
pub enum CliClientError {
    #[error(transparent)]
    Profiles(#[from] ProfileStoreError),
    #[error("unknown profile '{0}', run canopy auth login --profile {0} --server <origin>")]
    UnknownProfile(ProfileName),
    #[error(
        "set --server (CANOPY_CLI_SERVER) and --token (CANOPY_CLI_ACCESS_TOKEN) together when overriding credentials without a saved profile"
    )]
    PartialOverride,
    #[error(transparent)]
    Client(#[from] ClientError),
}

/// Configured CLI runtime holding profile storage, credential storage, OAuth login, and lazy [`CliClient`] construction.
pub struct CliContext {
    profiles: Arc<dyn ProfileStore>,
    credentials: Arc<dyn CredentialStore>,
    oauth: Arc<dyn OAuthClient>,
    login: LoginService,
}

impl CliContext {
    pub fn new(
        profiles: Arc<dyn ProfileStore>,
        credentials: Arc<dyn CredentialStore>,
        oauth: Arc<dyn OAuthClient>,
    ) -> Self {
        let login = LoginService::new(
            Arc::clone(&profiles),
            Arc::clone(&credentials),
            Arc::clone(&oauth),
        );

        Self {
            profiles,
            credentials,
            oauth,
            login,
        }
    }

    pub fn from_env() -> anyhow::Result<Self> {
        let config_dir = default_config_dir();

        let store_kind = CredentialStoreKind::from_env(
            "CANOPY_CLI_CREDENTIAL_STORE",
            CredentialStoreKind::File,
        )?;

        let profiles: Arc<dyn ProfileStore> = Arc::new(FileProfileStore::new(config_dir.clone()));

        let credentials: Arc<dyn CredentialStore> =
            store_kind.build_store(config_dir, "canopy-cli");

        let oauth: Arc<dyn OAuthClient> = Arc::new(StandardOAuthClient::new(
            CLI_CLIENT_ID,
            Arc::new(LoopbackOAuthBrowser),
        )?);

        Ok(Self::new(profiles, credentials, oauth))
    }

    pub fn profiles(&self) -> Result<Vec<Profile>, ProfileStoreError> {
        self.profiles.list()
    }

    pub async fn login(
        &self,
        name: &ProfileName,
        server: &ServerOrigin,
        options: AuthorizeOptions,
    ) -> Result<Profile, LoginError> {
        self.login.login(name, server, None, options).await
    }

    pub fn connect(
        &self,
        requested_profile: Option<&ProfileName>,
        server_override: Option<ServerOrigin>,
        token_override: Option<AccessToken>,
    ) -> Result<CliClient, CliClientError> {
        CliClient::connect(
            self.profiles.as_ref(),
            Arc::clone(&self.credentials),
            Arc::clone(&self.oauth),
            requested_profile,
            server_override,
            token_override,
        )
    }

    pub fn host_controller(&self, runtime: tokio::runtime::Handle) -> Arc<HostController> {
        HostController::new(
            runtime,
            Arc::clone(&self.profiles),
            Arc::clone(&self.credentials),
            Arc::clone(&self.oauth),
        )
    }
}

/// CLI wrapper around [`CanopyClient`] resolved from flags, env overrides, or saved profiles.
#[derive(Clone)]
pub struct CliClient(CanopyClient);

impl CliClient {
    pub fn connect(
        profiles: &dyn ProfileStore,
        credentials: Arc<dyn CredentialStore>,
        oauth: Arc<dyn OAuthClient>,
        requested_profile: Option<&ProfileName>,
        server_override: Option<ServerOrigin>,
        token_override: Option<AccessToken>,
    ) -> Result<Self, CliClientError> {
        if let (Some(server), Some(token)) = (&server_override, &token_override) {
            let tokens: Arc<dyn TokenProvider> = Arc::new(StaticTokenProvider::new(token.clone()));

            return Ok(Self(CanopyClient::connect(
                server.clone(),
                tokens,
                |api| Arc::new(canopy_client::PassthroughUserCache::new(api)),
            )?));
        }

        if requested_profile.is_none() && (server_override.is_some() || token_override.is_some()) {
            return Err(CliClientError::PartialOverride);
        }

        let default_name = ProfileName::default();
        let name = requested_profile.unwrap_or(&default_name);

        let profile = match profiles.get(name)? {
            Some(profile) => profile,
            None if server_override.is_some() || token_override.is_some() => {
                return Err(CliClientError::PartialOverride);
            }
            None => return Err(CliClientError::UnknownProfile(name.clone())),
        };

        let server = server_override.unwrap_or(profile.server);

        let tokens: Arc<dyn TokenProvider> = match token_override {
            Some(token) => Arc::new(StaticTokenProvider::new(token)),
            None => Arc::new(RefreshingTokenProvider::new(
                name.clone(),
                server.clone(),
                credentials,
                oauth,
            )),
        };

        Ok(Self(CanopyClient::connect(server, tokens, |api| {
            Arc::new(canopy_client::PassthroughUserCache::new(api))
        })?))
    }
}

impl Deref for CliClient {
    type Target = CanopyClient;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl From<CliClient> for CanopyClient {
    fn from(value: CliClient) -> Self {
        value.0
    }
}

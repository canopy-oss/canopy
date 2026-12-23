use std::{
    sync::Arc,
    time::{Duration, SystemTime},
};

use async_trait::async_trait;
use parking_lot::Mutex;

use super::{AccessToken, ProfileName, ServerOrigin};
use crate::services::{
    credentials::{CredentialStore, CredentialStoreError, Credentials},
    oauth::{OAuthClient, OAuthError},
};

const REFRESH_LEEWAY: Duration = Duration::from_secs(60);

/// Errors returned by [`TokenProvider`] operations.
#[derive(Debug, thiserror::Error)]
pub enum TokenError {
    #[error(transparent)]
    Credentials(#[from] CredentialStoreError),
    #[error(transparent)]
    OAuth(#[from] OAuthError),
}

/// Outbound port supplying fresh bearer tokens and credential revocation to a [`crate::CanopyClient`].
#[cfg_attr(any(test, feature = "mock"), mockall::automock)]
#[async_trait]
pub trait TokenProvider: Send + Sync + 'static {
    async fn access_token(&self) -> Result<AccessToken, TokenError>;

    fn invalidate(&self, rejected: &AccessToken);

    async fn revoke(&self) -> Result<(), TokenError>;
}

/// [`TokenProvider`] backed by a static bearer [`AccessToken`] (API tokens, CLI env overrides).
#[derive(Clone)]
pub struct StaticTokenProvider {
    token: AccessToken,
}

impl StaticTokenProvider {
    pub fn new(token: AccessToken) -> Self {
        Self { token }
    }
}

#[async_trait]
impl TokenProvider for StaticTokenProvider {
    async fn access_token(&self) -> Result<AccessToken, TokenError> {
        Ok(self.token.clone())
    }

    fn invalidate(&self, _rejected: &AccessToken) {}

    async fn revoke(&self) -> Result<(), TokenError> {
        Ok(())
    }
}

/// Self-refreshing [`TokenProvider`] backed by a [`CredentialStore`] and [`OAuthClient`].
pub struct RefreshingTokenProvider {
    profile: ProfileName,
    origin: ServerOrigin,
    credentials: Arc<dyn CredentialStore>,
    oauth: Arc<dyn OAuthClient>,
    cached: Mutex<Option<Credentials>>,
    invalidated: Mutex<Option<AccessToken>>,
    refresh_lock: futures::lock::Mutex<()>,
}

impl RefreshingTokenProvider {
    pub fn new(
        profile: ProfileName,
        origin: ServerOrigin,
        credentials: Arc<dyn CredentialStore>,
        oauth: Arc<dyn OAuthClient>,
    ) -> Self {
        Self {
            profile,
            origin,
            credentials,
            oauth,
            cached: Mutex::new(None),
            invalidated: Mutex::new(None),
            refresh_lock: futures::lock::Mutex::new(()),
        }
    }

    fn is_fresh(credentials: &Credentials) -> bool {
        credentials.expires_at > SystemTime::now() + REFRESH_LEEWAY
    }
}

#[async_trait]
impl TokenProvider for RefreshingTokenProvider {
    async fn access_token(&self) -> Result<AccessToken, TokenError> {
        if let Some(cached) = self.cached.lock().as_ref()
            && Self::is_fresh(cached)
        {
            return Ok(cached.access_token.clone());
        }

        let _guard = self.refresh_lock.lock().await;

        if let Some(cached) = self.cached.lock().as_ref()
            && Self::is_fresh(cached)
        {
            return Ok(cached.access_token.clone());
        }

        let mut current = self.credentials.load(&self.profile, &self.origin)?;

        let was_invalidated = self
            .invalidated
            .lock()
            .as_ref()
            .is_some_and(|rejected| *rejected == current.access_token);

        if !Self::is_fresh(&current) || was_invalidated {
            current = self
                .oauth
                .refresh(&self.origin, &current.refresh_token)
                .await?;

            self.credentials
                .save(&self.profile, &self.origin, &current)?;

            *self.invalidated.lock() = None;
        }

        let token = current.access_token.clone();
        *self.cached.lock() = Some(current);

        Ok(token)
    }

    fn invalidate(&self, rejected: &AccessToken) {
        let mut cached = self.cached.lock();

        if cached
            .as_ref()
            .is_some_and(|credentials| credentials.access_token == *rejected)
        {
            *cached = None;
        }

        *self.invalidated.lock() = Some(rejected.clone());
    }

    async fn revoke(&self) -> Result<(), TokenError> {
        let _guard = self.refresh_lock.lock().await;

        let current = self.credentials.load(&self.profile, &self.origin)?;

        self.oauth.revoke(&self.origin, &current).await?;
        self.credentials.clear(&self.profile, &self.origin)?;
        *self.cached.lock() = None;
        *self.invalidated.lock() = None;

        Ok(())
    }
}

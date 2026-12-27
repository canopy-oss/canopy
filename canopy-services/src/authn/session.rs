use std::sync::Arc;

use async_trait::async_trait;
use aws_lc_rs::digest::{SHA256, digest};
use canopy_server_repositories::{
    session::{Session, SessionRepository},
    tenant::TenantId,
    users::UserId,
};
use chrono::{DateTime, Duration, Utc};
use openidconnect::CsrfToken;
use uuid::Uuid;

use crate::authn::oauth::{CanopyOAuthSubject, OAuthConsentService};

use super::{
    AccountVerifier, AuthenticationServiceError as Error, SessionIssuer, valid_login_secret,
};

#[cfg(test)]
mod tests;

pub fn session_hash(token: &str) -> Vec<u8> {
    digest(&SHA256, token.as_bytes()).as_ref().to_vec()
}

const DEFAULT_SESSION_IDLE_LIFETIME_SECONDS: u32 = 7 * 24 * 60 * 60;
const DEFAULT_SESSION_MAX_LIFETIME_SECONDS: u32 = 30 * 24 * 60 * 60;
const DEFAULT_SESSION_REFRESH_INTERVAL_SECONDS: u32 = 60 * 60;

pub struct SessionService {
    repository: Arc<dyn SessionRepository>,
    accounts: AccountVerifier,
    lifetime: Duration,
    max_lifetime: Duration,
    refresh_interval: Duration,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SessionConfig {
    /// Sliding idle timeout for browser sessions.
    pub lifetime_seconds: u32,
    /// Absolute maximum lifetime for browser sessions regardless of activity.
    pub max_lifetime_seconds: u32,
    /// Minimum elapsed time before an active session's idle expiry is extended in storage.
    pub refresh_interval_seconds: u32,
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            lifetime_seconds: DEFAULT_SESSION_IDLE_LIFETIME_SECONDS,
            max_lifetime_seconds: DEFAULT_SESSION_MAX_LIFETIME_SECONDS,
            refresh_interval_seconds: DEFAULT_SESSION_REFRESH_INTERVAL_SECONDS,
        }
    }
}

impl SessionService {
    pub fn new(
        repository: Arc<dyn SessionRepository>,
        accounts: AccountVerifier,
        config: SessionConfig,
    ) -> Result<Self, Error> {
        if config.lifetime_seconds == 0 || config.max_lifetime_seconds < config.lifetime_seconds {
            return Err(Error::InvalidSessionConfiguration);
        }

        Ok(Self {
            repository,
            accounts,
            lifetime: Duration::seconds(config.lifetime_seconds.into()),
            max_lifetime: Duration::seconds(config.max_lifetime_seconds.into()),
            refresh_interval: Duration::seconds(config.refresh_interval_seconds.into()),
        })
    }

    pub(super) async fn issue(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
        identity_provider_issuer: String,
        authenticated_at: DateTime<Utc>,
    ) -> Result<(String, DateTime<Utc>), Error> {
        let token = CsrfToken::new_random_len(32).secret().clone();
        let created_at = Utc::now();
        let expires_at = created_at + self.lifetime;
        let cookie_expires_at = created_at + self.max_lifetime;

        let session = Session {
            id: Uuid::new_v4(),
            tenant_id,
            user_id,
            identity_provider_issuer,
            authenticated_at,
            created_at,
            expires_at,
            revoked_at: None,
            token_hash: session_hash(&token),
        };

        self.repository.create(session).await?;

        Ok((token, cookie_expires_at))
    }

    #[tracing::instrument(skip_all, level = "debug")]
    pub async fn sweep_expired(&self) -> Result<(), Error> {
        self.repository.delete_expired(Utc::now()).await?;

        Ok(())
    }

    #[tracing::instrument(skip_all, level = "debug")]
    pub async fn verify(&self, token: &str) -> Result<Session, Error> {
        self.verify_inner(token, None).await
    }

    #[tracing::instrument(skip_all, level = "debug", fields(tenant = %tenant_slug))]
    pub async fn verify_for_tenant(
        &self,
        token: &str,
        tenant_slug: &str,
    ) -> Result<Session, Error> {
        self.verify_inner(token, Some(tenant_slug)).await
    }

    async fn verify_inner(
        &self,
        token: &str,
        expected_tenant_slug: Option<&str>,
    ) -> Result<Session, Error> {
        if !valid_login_secret(token) {
            return Err(Error::InvalidSessionToken);
        }

        let hash = session_hash(token);

        let found = self.repository.find(hash.as_ref()).await?;
        let now = Utc::now();

        let mut session = found
            .filter(|session| {
                session.revoked_at.is_none()
                    && session.expires_at > now
                    && now < session.created_at + self.max_lifetime
            })
            .ok_or(Error::InvalidSessionToken)?;

        let account = self
            .accounts
            .verify(session.tenant_id, session.user_id)
            .await?
            .ok_or(Error::InvalidSessionToken)?;

        if !account.user.is_human() {
            return Err(Error::InvalidSessionToken);
        }

        if let Some(expected) = expected_tenant_slug {
            let expected =
                canopy_server_repositories::tenant::TenantSlug::try_from(expected.to_owned())
                    .map_err(|_| Error::InvalidSessionToken)?;

            if account.tenant.slug != expected {
                return Err(Error::InvalidSessionToken);
            }
        }

        let max_expires_at = session.created_at + self.max_lifetime;
        let target_expires_at = (now + self.lifetime).min(max_expires_at);

        if target_expires_at > session.expires_at
            && target_expires_at - session.expires_at >= self.refresh_interval
        {
            self.repository
                .extend(session.id, target_expires_at)
                .await?;
            session.expires_at = target_expires_at;
        }

        Ok(session)
    }

    #[tracing::instrument(
        skip_all,
        fields(tenant_id = %session.tenant_id, user_id = %session.user_id)
    )]
    pub async fn logout_everywhere(
        &self,
        session: &Session,
        oauth: &OAuthConsentService,
    ) -> Result<(), Error> {
        let subject = CanopyOAuthSubject::new(session.tenant_id, session.user_id);

        for grant in oauth.list_active_grants(subject).await? {
            oauth.revoke_user_grant(subject, &grant.consent_id).await?;
        }

        self.repository
            .revoke_user(session.tenant_id, session.user_id, Utc::now())
            .await?;

        tracing::info!(
            tenant_id = %session.tenant_id,
            user_id = %session.user_id,
            "revoked all sessions and OAuth grants for user"
        );

        Ok(())
    }

    #[tracing::instrument(skip_all, fields(session_id = %id))]
    pub async fn revoke(&self, id: Uuid) -> Result<(), Error> {
        self.repository.revoke(id, Utc::now()).await?;

        tracing::info!(session_id = %id, "revoked session");

        Ok(())
    }
}

#[async_trait]
impl SessionIssuer for SessionService {
    async fn issue(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
        identity_provider_issuer: String,
        authenticated_at: DateTime<Utc>,
    ) -> Result<(String, DateTime<Utc>), Error> {
        SessionService::issue(
            self,
            tenant_id,
            user_id,
            identity_provider_issuer,
            authenticated_at,
        )
        .await
    }
}

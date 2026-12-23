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

pub struct SessionService {
    repository: Arc<dyn SessionRepository>,
    accounts: AccountVerifier,
    lifetime: Duration,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SessionConfig {
    pub lifetime_seconds: u32,
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            lifetime_seconds: 3600,
        }
    }
}

impl SessionService {
    pub fn new(
        repository: Arc<dyn SessionRepository>,
        accounts: AccountVerifier,
        config: SessionConfig,
    ) -> Result<Self, Error> {
        if config.lifetime_seconds == 0 {
            return Err(Error::InvalidSessionConfiguration);
        }

        Ok(Self {
            repository,
            accounts,
            lifetime: Duration::seconds(config.lifetime_seconds.into()),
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

        Ok((token, expires_at))
    }

    pub async fn sweep_expired(&self) -> Result<(), Error> {
        self.repository.delete_expired(Utc::now()).await?;

        Ok(())
    }

    pub async fn verify(&self, token: &str) -> Result<Session, Error> {
        self.verify_inner(token, None).await
    }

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

        let session = self
            .repository
            .find(hash.as_ref())
            .await?
            .filter(|session| session.revoked_at.is_none() && session.expires_at > Utc::now())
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

        Ok(session)
    }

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

        Ok(())
    }

    pub async fn revoke(&self, id: Uuid) -> Result<(), Error> {
        self.repository.revoke(id, Utc::now()).await?;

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

use std::sync::Arc;

use async_trait::async_trait;
use aws_lc_rs::{
    constant_time::verify_slices_are_equal,
    digest::{SHA256, digest},
};
use canopy_server_repositories::{
    passkey::{
        NewPasskeySetupToken, NewUserPasskey, PasskeyRepository, PasskeyRepositoryError,
        PasskeySetupToken,
    },
    tenant::{AuthConfig, Tenant, TenantId, TenantRepository, TenantRepositoryError, TenantSlug},
    users::{User, UserKind, UserRepository, UserRepositoryError, UserRole, UserStatus},
};
use chrono::{DateTime, Duration, Utc};
use openidconnect::CsrfToken;
use url::Url;
use uuid::Uuid;
use webauthn_rs::{Webauthn, WebauthnBuilder, prelude::Passkey};

use super::{
    AuthenticationServiceError, CallbackOutcome, LoginSession, OAuthLoginResult,
    PasskeyLoginStarter, SessionIssuer, TenantLogin, login, oauth::PublicOrigin,
    valid_login_secret, valid_return_path,
};

mod challenge_store;
#[cfg(test)]
mod tests;

pub use challenge_store::{
    MokaPasskeyChallengeStore, PasskeyChallengeStore, PasskeyLoginTicket,
    PendingPasskeyAuthentication, PendingPasskeyRegistration,
};
pub use webauthn_rs::prelude::{
    CreationChallengeResponse, PublicKeyCredential, RegisterPublicKeyCredential,
    RequestChallengeResponse,
};

const PASSKEY_ISSUER: &str = "canopy:passkey";
const DEFAULT_TENANT_SLUG: &str = "default";
const SETUP_TOKEN_TTL_MINUTES: i64 = 30;

/// Errors returned by [`PasskeyService`].
#[derive(Debug, thiserror::Error)]
pub enum PasskeyServiceError {
    #[error("invalid WebAuthn relying party origin: {0}")]
    InvalidOrigin(#[source] anyhow::Error),
    #[error("tenant not found")]
    TenantNotFound,
    #[error("tenant does not use passkey authentication")]
    UnsupportedAuthMode,
    #[error("passkey setup is required before signing in")]
    SetupRequired,
    #[error("invalid or expired passkey setup token")]
    InvalidSetupToken,
    #[error("invalid or expired passkey login challenge")]
    InvalidChallenge,
    #[error("user is inactive")]
    InactiveUser,
    #[error("passkey verification failed: {0}")]
    VerificationFailed(#[source] anyhow::Error),
    #[error("internal passkey error: {0}")]
    Internal(#[source] anyhow::Error),
}

impl From<PasskeyRepositoryError> for PasskeyServiceError {
    fn from(error: PasskeyRepositoryError) -> Self {
        match error {
            PasskeyRepositoryError::DuplicateCredential => {
                Self::VerificationFailed(anyhow::anyhow!("passkey is already registered"))
            }
            PasskeyRepositoryError::NotFound => Self::TenantNotFound,
            PasskeyRepositoryError::EngineError(err) => Self::Internal(err),
        }
    }
}

impl From<TenantRepositoryError> for PasskeyServiceError {
    fn from(error: TenantRepositoryError) -> Self {
        Self::Internal(error.into())
    }
}

impl From<UserRepositoryError> for PasskeyServiceError {
    fn from(error: UserRepositoryError) -> Self {
        Self::Internal(error.into())
    }
}

impl From<AuthenticationServiceError> for PasskeyServiceError {
    fn from(error: AuthenticationServiceError) -> Self {
        Self::Internal(error.into())
    }
}

/// Issued one-time passkey setup link.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssuedPasskeySetupLink {
    pub tenant_slug: TenantSlug,
    pub display_name: String,
    pub url: String,
    pub expires_at: DateTime<Utc>,
}

/// Public display details for a valid passkey setup token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PasskeySetupInfo {
    pub tenant_slug: TenantSlug,
    pub display_name: String,
    pub email: String,
}

/// Public details for an in-flight passkey login page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PasskeyLoginInfo {
    pub tenant_slug: TenantSlug,
    pub has_passkeys: bool,
}

/// Challenge payload returned when starting WebAuthn passkey registration.
pub struct PasskeyRegistrationStart {
    pub challenge_id: String,
    pub options: CreationChallengeResponse,
}

/// Session established immediately after registering a passkey via a one-time setup link.
#[derive(Debug, Clone)]
pub struct PasskeyRegistrationSession {
    pub tenant_slug: String,
    pub token: String,
    pub expires_at: DateTime<Utc>,
    pub return_path: String,
}

/// WebAuthn passkey registration and authentication service.
pub struct PasskeyService {
    webauthn: Webauthn,
    public_origin: PublicOrigin,
    passkey_repository: Arc<dyn PasskeyRepository>,
    tenant_repository: Arc<dyn TenantRepository>,
    user_repository: Arc<dyn UserRepository>,
    session_issuer: Arc<dyn SessionIssuer>,
    challenges: Arc<dyn PasskeyChallengeStore>,
}

impl PasskeyService {
    pub fn new(
        public_origin: PublicOrigin,
        passkey_repository: Arc<dyn PasskeyRepository>,
        tenant_repository: Arc<dyn TenantRepository>,
        user_repository: Arc<dyn UserRepository>,
        session_issuer: Arc<dyn SessionIssuer>,
        challenges: Arc<dyn PasskeyChallengeStore>,
    ) -> Result<Self, PasskeyServiceError> {
        let rp_origin = Url::parse(public_origin.as_str())
            .map_err(|err| PasskeyServiceError::InvalidOrigin(err.into()))?;

        let rp_id = rp_origin
            .host_str()
            .ok_or_else(|| PasskeyServiceError::InvalidOrigin(anyhow::anyhow!("missing host")))?;

        let webauthn = WebauthnBuilder::new(rp_id, &rp_origin)
            .map_err(|err| PasskeyServiceError::InvalidOrigin(err.into()))?
            .rp_name("Canopy")
            .build()
            .map_err(|err| PasskeyServiceError::InvalidOrigin(err.into()))?;

        Ok(Self {
            webauthn,
            public_origin,
            passkey_repository,
            tenant_repository,
            user_repository,
            session_issuer,
            challenges,
        })
    }

    /// Returns whether the tenant has at least one registered passkey credential.
    #[tracing::instrument(skip_all, level = "debug", fields(%tenant_id))]
    pub async fn has_any_passkeys(&self, tenant_id: TenantId) -> Result<bool, PasskeyServiceError> {
        let passkeys = self
            .passkey_repository
            .list_passkeys_for_tenant(tenant_id)
            .await?;

        Ok(!passkeys.is_empty())
    }

    /// Issues a one-time passkey setup link for a specific tenant and user.
    #[tracing::instrument(
        skip_all,
        fields(%tenant_id, tenant = %tenant_slug, user_id = %user.id)
    )]
    pub async fn issue_setup_link(
        &self,
        tenant_id: TenantId,
        tenant_slug: TenantSlug,
        user: &User,
    ) -> Result<IssuedPasskeySetupLink, PasskeyServiceError> {
        if !user.is_human() || user.status != UserStatus::Active {
            return Err(PasskeyServiceError::InactiveUser);
        }

        let now = Utc::now();

        let _ = self
            .passkey_repository
            .delete_expired_setup_tokens(now)
            .await;

        let raw_token = CsrfToken::new_random_len(32).secret().clone();
        let token_hash = hash_setup_token(&raw_token);
        let expires_at = now + Duration::minutes(SETUP_TOKEN_TTL_MINUTES);

        self.passkey_repository
            .create_setup_token(NewPasskeySetupToken {
                tenant_id,
                user_id: user.id,
                token_hash,
                expires_at,
            })
            .await?;

        let url = format!(
            "{}/auth/passkey/setup?token={raw_token}",
            self.public_origin.as_str().trim_end_matches('/'),
        );

        Ok(IssuedPasskeySetupLink {
            tenant_slug,
            display_name: user.display_name.clone(),
            url,
            expires_at,
        })
    }

    /// Issues a one-time passkey setup link for the named tenant (or `default` / sole passkey tenant).
    #[tracing::instrument(skip_all)]
    pub async fn create_setup_link_for_tenant(
        &self,
        tenant_slug: Option<&TenantSlug>,
    ) -> Result<IssuedPasskeySetupLink, PasskeyServiceError> {
        let tenant = self.resolve_passkey_tenant(tenant_slug).await?;

        if !matches!(tenant.auth, AuthConfig::Passkey) {
            return Err(PasskeyServiceError::UnsupportedAuthMode);
        }

        let humans = self
            .user_repository
            .list(tenant.id, Some(UserKind::Human))
            .await?;

        let owner = humans
            .iter()
            .find(|user| user.status == UserStatus::Active && user.role == UserRole::Owner)
            .or_else(|| humans.iter().find(|user| user.status == UserStatus::Active))
            .ok_or(PasskeyServiceError::InactiveUser)?;

        self.issue_setup_link(tenant.id, tenant.slug, owner).await
    }

    /// Reads display details for a valid, unconsumed setup token without consuming it.
    #[tracing::instrument(skip_all, level = "debug")]
    pub async fn inspect_setup_token(
        &self,
        raw_token: &str,
    ) -> Result<PasskeySetupInfo, PasskeyServiceError> {
        let (_, tenant, user) = self.validate_setup_token(raw_token).await?;

        Ok(PasskeySetupInfo {
            tenant_slug: tenant.slug,
            display_name: user.display_name.clone(),
            email: user.email().unwrap_or_default().to_owned(),
        })
    }

    /// Starts a WebAuthn passkey registration ceremony authorized by `raw_token`.
    #[tracing::instrument(skip_all)]
    pub async fn start_registration(
        &self,
        raw_token: &str,
    ) -> Result<PasskeyRegistrationStart, PasskeyServiceError> {
        let (setup_token, tenant, user) = self.validate_setup_token(raw_token).await?;

        let existing = self
            .passkey_repository
            .list_passkeys_for_user(tenant.id, user.id)
            .await?;

        let exclude_ids: Vec<_> = existing
            .into_iter()
            .filter_map(|record| {
                serde_json::from_value::<Passkey>(record.passkey_json)
                    .ok()
                    .map(|passkey| passkey.cred_id().clone())
            })
            .collect();

        let exclude = (!exclude_ids.is_empty()).then_some(exclude_ids);
        let user_name = user.email().unwrap_or(user.display_name.as_str());

        let (options, registration) = self
            .webauthn
            .start_passkey_registration(Uuid::from(user.id), user_name, &user.display_name, exclude)
            .map_err(|err| PasskeyServiceError::Internal(err.into()))?;

        let challenge_id = CsrfToken::new_random_len(32).secret().clone();

        self.challenges
            .insert_registration(
                challenge_id.clone(),
                PendingPasskeyRegistration {
                    setup_token_id: setup_token.id,
                    tenant_id: tenant.id,
                    tenant_slug: tenant.slug,
                    user_id: user.id,
                    registration,
                },
            )
            .await;

        Ok(PasskeyRegistrationStart {
            challenge_id,
            options,
        })
    }

    /// Starts a passkey sign-in transaction and stores its short-lived browser-bound ticket.
    #[tracing::instrument(skip_all, fields(%tenant_id, tenant = %tenant_slug))]
    pub async fn start_login(
        &self,
        tenant_id: TenantId,
        tenant_slug: TenantSlug,
        return_path: Option<String>,
        oauth_transaction_id: Option<Uuid>,
    ) -> Result<TenantLogin, PasskeyServiceError> {
        let state = CsrfToken::new_random_len(32);
        let browser_binding = CsrfToken::new_random_len(32);

        let return_path = match return_path {
            Some(path) if valid_return_path(&path) => path,
            _ => format!("/t/{tenant_slug}/"),
        };

        let expires_at = Utc::now() + Duration::minutes(5);

        let mut authorization_url = Url::parse(&self.public_origin.join_path("/auth/passkey"))
            .map_err(|err| PasskeyServiceError::InvalidOrigin(err.into()))?;

        authorization_url
            .query_pairs_mut()
            .append_pair("state", state.secret());

        self.challenges
            .insert_login_ticket(
                state.secret().clone(),
                PasskeyLoginTicket {
                    tenant_id,
                    tenant_slug,
                    browser_binding_hash: login::hash(browser_binding.secret()),
                    return_path,
                    oauth_transaction_id,
                    expires_at,
                },
            )
            .await;

        Ok(TenantLogin {
            authorization_url,
            state,
            browser_binding,
            expires_at,
        })
    }

    /// Verifies a WebAuthn registration response, saves the passkey, consumes the setup token, and starts a session.
    #[tracing::instrument(skip_all)]
    pub async fn finish_registration(
        &self,
        challenge_id: &str,
        credential: RegisterPublicKeyCredential,
    ) -> Result<PasskeyRegistrationSession, PasskeyServiceError> {
        if !valid_login_secret(challenge_id) {
            return Err(PasskeyServiceError::InvalidChallenge);
        }

        let pending = self
            .challenges
            .take_registration(challenge_id)
            .await
            .ok_or(PasskeyServiceError::InvalidChallenge)?;

        let tenant = self
            .tenant_repository
            .get(pending.tenant_id)
            .await?
            .ok_or(PasskeyServiceError::TenantNotFound)?;

        if !matches!(tenant.auth, AuthConfig::Passkey) {
            return Err(PasskeyServiceError::UnsupportedAuthMode);
        }

        let user = self
            .user_repository
            .get(pending.tenant_id, pending.user_id)
            .await?
            .filter(|user| user.is_human() && user.status == UserStatus::Active)
            .ok_or(PasskeyServiceError::InactiveUser)?;

        let passkey = self
            .webauthn
            .finish_passkey_registration(&credential, &pending.registration)
            .map_err(|err| PasskeyServiceError::VerificationFailed(err.into()))?;

        let now = Utc::now();
        let credential_id = passkey.cred_id().as_slice().to_vec();

        let passkey_json = serde_json::to_value(&passkey)
            .map_err(|err| PasskeyServiceError::Internal(err.into()))?;

        let mut tx = self.passkey_repository.begin_transaction().await?;

        let consumed = tx.consume_setup_token(pending.setup_token_id, now).await?;

        if !consumed {
            return Err(PasskeyServiceError::InvalidSetupToken);
        }

        tx.create_passkey(NewUserPasskey {
            tenant_id: pending.tenant_id,
            user_id: user.id,
            credential_id,
            passkey_json,
        })
        .await?;

        tx.commit().await?;

        tracing::info!(
            tenant_id = %pending.tenant_id,
            user_id = %user.id,
            "registered passkey"
        );

        let (token, expires_at) = self
            .session_issuer
            .issue(pending.tenant_id, user.id, PASSKEY_ISSUER.to_owned(), now)
            .await?;

        let return_path = format!("/t/{}/", pending.tenant_slug);

        Ok(PasskeyRegistrationSession {
            tenant_slug: pending.tenant_slug.to_string(),
            token,
            expires_at,
            return_path,
        })
    }

    /// Inspects an in-flight passkey login ticket and reports whether passkeys are registered.
    #[tracing::instrument(skip_all, level = "debug")]
    pub async fn inspect_login(
        &self,
        state: &str,
        browser_binding: Option<&str>,
    ) -> Result<PasskeyLoginInfo, PasskeyServiceError> {
        let ticket = self.validate_login_ticket(state, browser_binding).await?;
        let has_passkeys = self.has_any_passkeys(ticket.tenant_id).await?;

        Ok(PasskeyLoginInfo {
            tenant_slug: ticket.tenant_slug,
            has_passkeys,
        })
    }

    /// Starts a WebAuthn authentication ceremony for an in-flight passkey login ticket.
    #[tracing::instrument(skip_all)]
    pub async fn start_authentication(
        &self,
        state: &str,
        browser_binding: Option<&str>,
    ) -> Result<RequestChallengeResponse, PasskeyServiceError> {
        let ticket = self.validate_login_ticket(state, browser_binding).await?;

        let records = self
            .passkey_repository
            .list_passkeys_for_tenant(ticket.tenant_id)
            .await?;

        if records.is_empty() {
            return Err(PasskeyServiceError::SetupRequired);
        }

        let passkeys: Vec<Passkey> = records
            .into_iter()
            .map(|record| {
                serde_json::from_value(record.passkey_json)
                    .map_err(|err| PasskeyServiceError::Internal(err.into()))
            })
            .collect::<Result<_, _>>()?;

        let (options, authentication) = self
            .webauthn
            .start_passkey_authentication(&passkeys)
            .map_err(|err| PasskeyServiceError::Internal(err.into()))?;

        self.challenges
            .insert_authentication(
                state.to_owned(),
                PendingPasskeyAuthentication {
                    tenant_id: ticket.tenant_id,
                    authentication,
                },
            )
            .await;

        Ok(options)
    }

    /// Verifies a WebAuthn assertion and completes either web session login or an OAuth transaction.
    #[tracing::instrument(skip_all)]
    pub async fn finish_authentication(
        &self,
        state: &str,
        browser_binding: Option<&str>,
        credential: PublicKeyCredential,
    ) -> Result<CallbackOutcome, PasskeyServiceError> {
        if !valid_login_secret(state) || !browser_binding.is_some_and(valid_login_secret) {
            return Err(PasskeyServiceError::InvalidChallenge);
        }

        let pending_auth = self
            .challenges
            .take_authentication(state)
            .await
            .ok_or(PasskeyServiceError::InvalidChallenge)?;

        let ticket = self
            .challenges
            .take_login_ticket(state)
            .await
            .ok_or(PasskeyServiceError::InvalidChallenge)?;

        verify_ticket_binding(&ticket, browser_binding, Utc::now())?;

        if ticket.tenant_id != pending_auth.tenant_id {
            return Err(PasskeyServiceError::InvalidChallenge);
        }

        let tenant = self
            .tenant_repository
            .get(ticket.tenant_id)
            .await?
            .ok_or(PasskeyServiceError::TenantNotFound)?;

        if !matches!(tenant.auth, AuthConfig::Passkey) {
            return Err(PasskeyServiceError::UnsupportedAuthMode);
        }

        let auth_result = self
            .webauthn
            .finish_passkey_authentication(&credential, &pending_auth.authentication)
            .map_err(|err| PasskeyServiceError::VerificationFailed(err.into()))?;

        let stored = self
            .passkey_repository
            .find_passkey_by_credential_id(ticket.tenant_id, auth_result.cred_id().as_slice())
            .await?
            .ok_or_else(|| {
                PasskeyServiceError::VerificationFailed(anyhow::anyhow!(
                    "registered passkey not found"
                ))
            })?;

        let user = self
            .user_repository
            .get(ticket.tenant_id, stored.user_id)
            .await?
            .filter(|user| user.is_human() && user.status == UserStatus::Active)
            .ok_or(PasskeyServiceError::InactiveUser)?;

        let mut passkey: Passkey = serde_json::from_value(stored.passkey_json)
            .map_err(|err| PasskeyServiceError::Internal(err.into()))?;

        passkey.update_credential(&auth_result);

        let updated_json = serde_json::to_value(&passkey)
            .map_err(|err| PasskeyServiceError::Internal(err.into()))?;

        let now = Utc::now();

        self.passkey_repository
            .update_passkey(ticket.tenant_id, stored.id, updated_json, now)
            .await?;

        if let Some(oauth_transaction_id) = ticket.oauth_transaction_id {
            tracing::info!(
                tenant_id = %ticket.tenant_id,
                user_id = %user.id,
                %oauth_transaction_id,
                "completed passkey login for OAuth transaction"
            );

            return Ok(CallbackOutcome::OAuthLogin(OAuthLoginResult {
                tenant_id: ticket.tenant_id,
                tenant_slug: ticket.tenant_slug.to_string(),
                user_id: user.id,
                state: state.to_owned(),
                oauth_transaction_id,
            }));
        }

        let (token, expires_at) = self
            .session_issuer
            .issue(ticket.tenant_id, user.id, PASSKEY_ISSUER.to_owned(), now)
            .await?;

        tracing::info!(
            tenant_id = %ticket.tenant_id,
            user_id = %user.id,
            "completed passkey login"
        );

        Ok(CallbackOutcome::WebSession(LoginSession {
            tenant_slug: ticket.tenant_slug.to_string(),
            token,
            expires_at,
            state: state.to_owned(),
            return_path: ticket.return_path,
        }))
    }

    async fn resolve_passkey_tenant(
        &self,
        tenant_slug: Option<&TenantSlug>,
    ) -> Result<Tenant, PasskeyServiceError> {
        if let Some(slug) = tenant_slug {
            return self
                .tenant_repository
                .get_by_slug(slug)
                .await?
                .ok_or(PasskeyServiceError::TenantNotFound);
        }

        let default_slug: TenantSlug = DEFAULT_TENANT_SLUG
            .parse()
            .expect("valid default tenant slug");

        if let Some(tenant) = self.tenant_repository.get_by_slug(&default_slug).await? {
            return Ok(tenant);
        }

        let passkey_tenants: Vec<Tenant> = self
            .tenant_repository
            .list()
            .await?
            .into_iter()
            .filter(|tenant| matches!(tenant.auth, AuthConfig::Passkey))
            .collect();

        if passkey_tenants.len() == 1 {
            return Ok(passkey_tenants.into_iter().next().unwrap());
        }

        Err(PasskeyServiceError::TenantNotFound)
    }

    async fn validate_setup_token(
        &self,
        raw_token: &str,
    ) -> Result<(PasskeySetupToken, Tenant, User), PasskeyServiceError> {
        if !valid_login_secret(raw_token) {
            return Err(PasskeyServiceError::InvalidSetupToken);
        }

        let token_hash = hash_setup_token(raw_token);

        let token = self
            .passkey_repository
            .get_setup_token_by_hash(&token_hash)
            .await?
            .ok_or(PasskeyServiceError::InvalidSetupToken)?;

        if token.consumed_at.is_some() || token.expires_at <= Utc::now() {
            return Err(PasskeyServiceError::InvalidSetupToken);
        }

        let tenant = self
            .tenant_repository
            .get(token.tenant_id)
            .await?
            .ok_or(PasskeyServiceError::TenantNotFound)?;

        if !matches!(tenant.auth, AuthConfig::Passkey) {
            return Err(PasskeyServiceError::UnsupportedAuthMode);
        }

        let user = self
            .user_repository
            .get(token.tenant_id, token.user_id)
            .await?
            .filter(|user| user.is_human() && user.status == UserStatus::Active)
            .ok_or(PasskeyServiceError::InactiveUser)?;

        Ok((token, tenant, user))
    }

    async fn validate_login_ticket(
        &self,
        state: &str,
        browser_binding: Option<&str>,
    ) -> Result<PasskeyLoginTicket, PasskeyServiceError> {
        if !valid_login_secret(state) || !browser_binding.is_some_and(valid_login_secret) {
            return Err(PasskeyServiceError::InvalidChallenge);
        }

        let ticket = self
            .challenges
            .get_login_ticket(state)
            .await
            .ok_or(PasskeyServiceError::InvalidChallenge)?;

        verify_ticket_binding(&ticket, browser_binding, Utc::now())?;

        Ok(ticket)
    }
}

#[async_trait]
impl PasskeyLoginStarter for PasskeyService {
    async fn start_login(
        &self,
        tenant_id: TenantId,
        tenant_slug: TenantSlug,
        return_path: Option<String>,
        oauth_transaction_id: Option<Uuid>,
    ) -> Result<TenantLogin, PasskeyServiceError> {
        PasskeyService::start_login(
            self,
            tenant_id,
            tenant_slug,
            return_path,
            oauth_transaction_id,
        )
        .await
    }
}

fn hash_setup_token(raw_token: &str) -> Vec<u8> {
    digest(&SHA256, raw_token.as_bytes()).as_ref().to_vec()
}

fn verify_ticket_binding(
    ticket: &PasskeyLoginTicket,
    browser_binding: Option<&str>,
    now: DateTime<Utc>,
) -> Result<(), PasskeyServiceError> {
    if ticket.expires_at <= now {
        return Err(PasskeyServiceError::InvalidChallenge);
    }

    let Some(binding) = browser_binding else {
        return Err(PasskeyServiceError::InvalidChallenge);
    };

    let provided_hash = login::hash(binding);

    verify_slices_are_equal(
        ticket.browser_binding_hash.as_bytes(),
        provided_hash.as_bytes(),
    )
    .map_err(|_| PasskeyServiceError::InvalidChallenge)
}

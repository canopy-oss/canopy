use std::time::Duration;

use async_trait::async_trait;
use canopy_server_repositories::{
    passkey::PasskeySetupTokenId,
    tenant::{TenantId, TenantSlug},
    users::UserId,
};
use chrono::{DateTime, Utc};
use moka::future::Cache;
use uuid::Uuid;
use webauthn_rs::prelude::{PasskeyAuthentication, PasskeyRegistration};

const DEFAULT_CHALLENGE_TTL: Duration = Duration::from_secs(300);
const DEFAULT_MAX_CHALLENGES: u64 = 4096;

/// Pending passkey login ticket linking browser state to a tenant login or OAuth transaction.
#[derive(Clone, Debug)]
pub struct PasskeyLoginTicket {
    pub tenant_id: TenantId,
    pub tenant_slug: TenantSlug,
    pub browser_binding_hash: String,
    pub return_path: String,
    pub oauth_transaction_id: Option<Uuid>,
    pub expires_at: DateTime<Utc>,
}

/// In-flight WebAuthn registration ceremony state.
#[derive(Clone)]
pub struct PendingPasskeyRegistration {
    pub setup_token_id: PasskeySetupTokenId,
    pub tenant_id: TenantId,
    pub tenant_slug: TenantSlug,
    pub user_id: UserId,
    pub registration: PasskeyRegistration,
}

/// In-flight WebAuthn authentication ceremony state.
#[derive(Clone)]
pub struct PendingPasskeyAuthentication {
    pub tenant_id: TenantId,
    pub authentication: PasskeyAuthentication,
}

/// Ephemeral store for in-flight WebAuthn challenges and passkey login tickets.
#[cfg_attr(any(test, feature = "mock"), mockall::automock)]
#[async_trait]
pub trait PasskeyChallengeStore: Send + Sync {
    async fn insert_login_ticket(&self, state: String, ticket: PasskeyLoginTicket);

    async fn get_login_ticket(&self, state: &str) -> Option<PasskeyLoginTicket>;

    async fn take_login_ticket(&self, state: &str) -> Option<PasskeyLoginTicket>;

    async fn insert_registration(&self, id: String, challenge: PendingPasskeyRegistration);

    async fn take_registration(&self, id: &str) -> Option<PendingPasskeyRegistration>;

    async fn insert_authentication(&self, state: String, challenge: PendingPasskeyAuthentication);

    async fn take_authentication(&self, state: &str) -> Option<PendingPasskeyAuthentication>;
}

/// Bounded in-memory [`PasskeyChallengeStore`] backed by `moka` with automatic TTL expiration.
pub struct MokaPasskeyChallengeStore {
    login_tickets: Cache<String, PasskeyLoginTicket>,
    registrations: Cache<String, PendingPasskeyRegistration>,
    authentications: Cache<String, PendingPasskeyAuthentication>,
}

impl MokaPasskeyChallengeStore {
    pub fn new() -> Self {
        Self::with_ttl(DEFAULT_CHALLENGE_TTL)
    }

    pub fn with_ttl(ttl: Duration) -> Self {
        Self {
            login_tickets: Cache::builder()
                .max_capacity(DEFAULT_MAX_CHALLENGES)
                .time_to_live(ttl)
                .build(),
            registrations: Cache::builder()
                .max_capacity(DEFAULT_MAX_CHALLENGES)
                .time_to_live(ttl)
                .build(),
            authentications: Cache::builder()
                .max_capacity(DEFAULT_MAX_CHALLENGES)
                .time_to_live(ttl)
                .build(),
        }
    }
}

impl Default for MokaPasskeyChallengeStore {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl PasskeyChallengeStore for MokaPasskeyChallengeStore {
    async fn insert_login_ticket(&self, state: String, ticket: PasskeyLoginTicket) {
        self.login_tickets.insert(state, ticket).await;
    }

    async fn get_login_ticket(&self, state: &str) -> Option<PasskeyLoginTicket> {
        self.login_tickets.get(state).await
    }

    async fn take_login_ticket(&self, state: &str) -> Option<PasskeyLoginTicket> {
        self.login_tickets.remove(state).await
    }

    async fn insert_registration(&self, id: String, challenge: PendingPasskeyRegistration) {
        self.registrations.insert(id, challenge).await;
    }

    async fn take_registration(&self, id: &str) -> Option<PendingPasskeyRegistration> {
        self.registrations.remove(id).await
    }

    async fn insert_authentication(&self, state: String, challenge: PendingPasskeyAuthentication) {
        self.authentications.insert(state, challenge).await;
    }

    async fn take_authentication(&self, state: &str) -> Option<PendingPasskeyAuthentication> {
        self.authentications.remove(state).await
    }
}

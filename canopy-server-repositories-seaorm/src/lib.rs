//! SeaORM repositories for SQLite and PostgreSQL.

mod acp_session;
mod connection;
pub mod entities;
mod error;
mod idempotency;
mod live_object;
mod migrations;
#[cfg(feature = "oauth-as")]
mod oauth;
mod passkey;
mod pending_login;
mod pending_oauth_authorization;
mod plugin;
mod session;
mod task;
mod tenant;
mod user;
mod webhook;

pub use acp_session::SeaOrmAcpSessionRepository;
pub use connection::connect;
pub use idempotency::SeaOrmIdempotencyRepository;
pub use live_object::SeaOrmLiveObjectRepository;
pub use migrations::{migrate, validate};
#[cfg(feature = "oauth-as")]
pub use oauth::SeaOrmOAuthRepository;
pub use passkey::SeaOrmPasskeyRepository;
pub use pending_login::SeaOrmPendingLoginRepository;
pub use pending_oauth_authorization::SeaOrmPendingOAuthAuthorizationRepository;
pub use plugin::SeaOrmPluginRepository;
pub use session::SeaOrmSessionRepository;
pub use task::SeaOrmTaskRepository;
pub use tenant::SeaOrmTenantRepository;
pub use user::SeaOrmUserRepository;
pub use webhook::SeaOrmWebhookRepository;

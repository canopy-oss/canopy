//! SeaORM repositories for SQLite and PostgreSQL.

mod connection;
pub mod entities;
mod error;
mod migrations;
mod oauth;
mod pending_login;
mod plugin;
mod tenant;
mod user;

pub use connection::connect;
pub use migrations::{migrate, validate};
pub use oauth::SeaOrmOAuthRepository;
pub use pending_login::SeaOrmPendingLoginRepository;
pub use plugin::SeaOrmPluginRepository;
pub use tenant::SeaOrmTenantRepository;
pub use user::SeaOrmUserRepository;

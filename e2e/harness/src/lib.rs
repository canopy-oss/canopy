//! Shared full-stack E2E test harness for Canopy.

pub mod acp;
pub mod client;
pub mod oidc;
pub mod plugins;
pub mod stack;

pub use acp::EmbeddedAcpHttpAgent;
pub use client::{EventsWsClient, LiveWsClient, TestHttpClient};
pub use oidc::{CLIENT_ID, CLIENT_SECRET, EmbeddedOidcIdp, OidcPersona};
pub use plugins::{build_synthetic_plugin_tgz, ensure_default_plugins_dir, workspace_root};
pub use stack::{MatrixProfile, SeededTenant, TestStack, TestStackOptions, ZeroconfStack};

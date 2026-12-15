//! Canopy MCP server exposing authenticated tenant plugin discovery and RPC invocation.

use canopy_services::oauth::AuthenticatedOAuthPrincipal;
use rmcp::service::{RequestContext, RoleServer};

pub use rmcp::model::ProtocolVersion;
pub use server::CanopyMcpServer;

#[cfg(feature = "axum")]
pub mod axum;
mod error;
mod server;

/// Extracts an authenticated OAuth principal from an MCP request context.
pub trait PrincipalExtractor: Send + Sync {
    fn extract<'a>(
        &self,
        context: &'a RequestContext<RoleServer>,
    ) -> Option<&'a AuthenticatedOAuthPrincipal>;
}

/// Extracts [`AuthenticatedOAuthPrincipal`] directly from MCP request context extensions.
#[derive(Clone, Copy, Debug, Default)]
pub struct ExtensionPrincipalExtractor;

impl PrincipalExtractor for ExtensionPrincipalExtractor {
    fn extract<'a>(
        &self,
        context: &'a RequestContext<RoleServer>,
    ) -> Option<&'a AuthenticatedOAuthPrincipal> {
        context.extensions.get::<AuthenticatedOAuthPrincipal>()
    }
}

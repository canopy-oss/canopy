//! OAuth 2.1 Authorization Server and Resource Server services built on `oauth-as`.

use std::sync::Arc;

use ::oauth_as::{AuthorizationResponse, Client, ErrorResponse, ValidatedAuthorizationRequest};
use async_trait::async_trait;

pub mod authorization;
pub mod authorization_request;
pub mod client_metadata;
mod client_registration;
pub mod config;
mod oauth_as;
pub mod origin;
pub mod resource;
pub mod subject;

pub use client_registration::{cli_client, desktop_client, first_party_clients, mobile_client};

pub use ::oauth_as::{
    AuthorizationRequest, AuthorizationServer, ClientId, ConsentRecord, IssuedToken,
    ProtectedResourceConfig, ProtectedResourceMetadata, ScopeSet, Storage,
};
pub use authorization::{
    AuthorizationRedirect, ConsentDetails, OAuthConsentError, OAuthConsentService,
    OAuthLoginCompletion, StartedAuthorization,
};
pub use authorization_request::CanopyAuthorizationRequest;
pub use canopy_protocol::ApiScope;
#[cfg(any(test, feature = "mock"))]
pub use client_metadata::MockClientMetadataResolver;
pub use client_metadata::{
    ClientMetadataResolver, ClientMetadataResolverError, HttpClientMetadataResolver,
};
pub use config::{OAuthConfig, OAuthConfigBuilder};
pub use origin::{PublicOrigin, PublicOriginError};
pub use resource::{AuthenticatedOAuthPrincipal, OAuthResourceError, OAuthResourceService};
pub use subject::CanopyOAuthSubject;

#[derive(Debug, thiserror::Error)]
pub enum OAuthServerError {
    #[error("direct OAuth error: {0}")]
    Direct(ErrorResponse),
    #[error("authorization request failed and should redirect to client")]
    Redirect { location: String },
    #[error("OAuth server engine error: {0}")]
    Internal(#[source] anyhow::Error),
}

/// Outbound port over the OAuth 2.1 authorization server protocol engine.
#[cfg_attr(any(test, feature = "mock"), mockall::automock)]
#[async_trait]
pub trait OAuthServer: Send + Sync {
    async fn register_client(&self, client: Client) -> Result<(), OAuthServerError>;

    async fn validate_authorization_request(
        &self,
        request: AuthorizationRequest<'static>,
    ) -> Result<ValidatedAuthorizationRequest, OAuthServerError>;

    async fn record_consent(
        &self,
        client_id: &ClientId,
        subject: &str,
        scope: &ScopeSet,
        resource: &[String],
    ) -> Result<ConsentRecord, OAuthServerError>;

    async fn issue_authorization_code(
        &self,
        request: &ValidatedAuthorizationRequest,
        subject: &str,
    ) -> Result<AuthorizationResponse, OAuthServerError>;

    async fn consents_for_subject(
        &self,
        subject: &str,
    ) -> Result<Vec<Arc<ConsentRecord>>, OAuthServerError>;

    async fn get_consent(
        &self,
        consent_id: &str,
    ) -> Result<Option<Arc<ConsentRecord>>, OAuthServerError>;

    async fn withdraw_consent(&self, consent_id: &str) -> Result<u64, OAuthServerError>;

    async fn introspect(
        &self,
        access_token: &str,
    ) -> Result<Option<Arc<IssuedToken>>, OAuthServerError>;
}

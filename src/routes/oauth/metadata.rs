use canopy_services::oauth::{IssuedTokens, OAuthConfig};
use serde::Serialize;

/// RFC 8414 OAuth Authorization Server Metadata document.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(super) struct AuthorizationServerMetadata {
    pub issuer: String,
    pub authorization_endpoint: String,
    pub token_endpoint: String,
    pub revocation_endpoint: String,
    pub response_types_supported: Vec<String>,
    pub grant_types_supported: Vec<String>,
    pub code_challenge_methods_supported: Vec<String>,
    pub token_endpoint_auth_methods_supported: Vec<String>,
    pub revocation_endpoint_auth_methods_supported: Vec<String>,
    pub scopes_supported: Vec<String>,
    pub authorization_response_iss_parameter_supported: bool,
    pub client_id_metadata_document_supported: bool,
}

/// RFC 6749 OAuth token response payload.
#[derive(Serialize)]
pub(super) struct TokenResponseBody {
    pub access_token: String,
    pub token_type: &'static str,
    pub expires_in: u32,
    pub refresh_token: String,
    pub scope: String,
}

impl From<IssuedTokens> for TokenResponseBody {
    fn from(tokens: IssuedTokens) -> Self {
        Self {
            access_token: tokens.access_token.into_secret(),
            token_type: "Bearer",
            expires_in: tokens.expires_in_seconds,
            refresh_token: tokens.refresh_token.into_secret(),
            scope: tokens.scopes.join(" "),
        }
    }
}

impl From<&OAuthConfig> for AuthorizationServerMetadata {
    fn from(config: &OAuthConfig) -> Self {
        Self {
            issuer: config.issuer.clone(),
            authorization_endpoint: format!("{}/oauth/authorize", config.issuer),
            token_endpoint: format!("{}/oauth/token", config.issuer),
            revocation_endpoint: format!("{}/oauth/revoke", config.issuer),
            response_types_supported: vec!["code".into()],
            grant_types_supported: vec!["authorization_code".into(), "refresh_token".into()],
            code_challenge_methods_supported: vec!["S256".into()],
            token_endpoint_auth_methods_supported: vec!["none".into()],
            revocation_endpoint_auth_methods_supported: vec!["none".into()],
            scopes_supported: config.supported_scopes.clone(),
            authorization_response_iss_parameter_supported: true,
            client_id_metadata_document_supported: true,
        }
    }
}

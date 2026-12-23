use std::borrow::Cow;

use canopy_server_repositories::oauth::PendingOAuthAuthorization;
use oauth_as::{
    AuthorizationRequest, ClientIdUrl, ScopeSet, ValidatedAuthorizationRequest,
    ValidatedClientIdDocument,
};

use super::{
    ClientMetadataResolver, OAuthConfig, OAuthConsentError, OAuthServer,
    authorization::error_redirect_location,
};

#[cfg(test)]
mod tests;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum RequestClient<'a> {
    FirstParty(super::client_registration::FirstPartyClientInfo),
    Metadata(&'a str),
}

impl RequestClient<'_> {
    pub(super) fn auto_approves(&self) -> bool {
        matches!(self, Self::FirstParty(info) if !info.requires_consent)
    }
}

impl<'a> From<&'a str> for RequestClient<'a> {
    fn from(id: &'a str) -> Self {
        match super::client_registration::first_party_client_info(id) {
            Some(info) => Self::FirstParty(info),
            None => Self::Metadata(id),
        }
    }
}

/// A Canopy authorization request received from a client or restored from consent.
pub struct CanopyAuthorizationRequest(AuthorizationRequest<'static>);

impl From<AuthorizationRequest<'static>> for CanopyAuthorizationRequest {
    fn from(request: AuthorizationRequest<'static>) -> Self {
        Self(request)
    }
}

impl From<PendingOAuthAuthorization> for CanopyAuthorizationRequest {
    fn from(pending: PendingOAuthAuthorization) -> Self {
        let mut request = AuthorizationRequest::default();
        request.response_type = Some(Cow::Borrowed("code"));
        request.client_id = Some(Cow::Owned(pending.client_id));
        request.scope = Some(Cow::Owned(pending.scopes.join(" ")));
        request.state = pending.state.map(Cow::Owned);
        request.code_challenge = Some(Cow::Owned(pending.code_challenge));
        request.code_challenge_method = Some(Cow::Borrowed("S256"));

        if pending.redirect_uri_was_explicit {
            request.redirect_uri = Some(Cow::Owned(pending.redirect_uri));
        }

        if !pending.resource.is_empty() {
            request.resource.push(Cow::Owned(pending.resource));
        }

        Self(request)
    }
}

impl CanopyAuthorizationRequest {
    pub fn from_pairs(params: Vec<(String, String)>) -> Self {
        Self(AuthorizationRequest::from_pairs(params))
    }

    fn client(&self) -> Result<RequestClient<'_>, OAuthConsentError> {
        self.0
            .client_id
            .as_deref()
            .filter(|id| !id.is_empty())
            .map(RequestClient::from)
            .ok_or(OAuthConsentError::InvalidClientId)
    }

    pub(super) async fn prepare_client(
        &self,
        config: &OAuthConfig,
        resolver: &dyn ClientMetadataResolver,
        server: &dyn OAuthServer,
    ) -> Result<String, OAuthConsentError> {
        let id = match self.client()? {
            RequestClient::FirstParty(info) => return Ok(info.name.to_owned()),
            RequestClient::Metadata(id) => id,
        };

        let policy = config.cimd_policy();

        let url =
            ClientIdUrl::parse(id, &policy).map_err(|_| OAuthConsentError::InvalidClientId)?;

        let bytes = resolver.fetch(&url, policy.max_document_bytes).await?;

        let document = ValidatedClientIdDocument::validate(&url, &bytes, &policy)
            .map_err(|_| OAuthConsentError::InvalidClientMetadata)?;

        let mut client = document.to_client();

        if client.allowed_scopes.is_empty()
            && let Ok(allowed) = ScopeSet::parse(&config.supported_scopes.join(" "))
        {
            client.allowed_scopes = allowed;
        }

        if client.default_scopes.is_empty()
            && let Ok(defaults) = ScopeSet::parse(&config.default_scopes.join(" "))
        {
            client.default_scopes = defaults;
        }

        let name = client.name.clone().unwrap_or_else(|| id.to_owned());

        server.register_client(client).await?;

        Ok(name)
    }

    fn with_default_resource(mut self, config: &OAuthConfig) -> AuthorizationRequest<'static> {
        if self.0.resource.is_empty()
            && let Some(resource) = config.default_resource()
        {
            self.0.resource.push(Cow::Owned(resource.to_owned()));
        }

        self.0
    }

    pub(super) async fn validate(
        self,
        config: &OAuthConfig,
        server: &dyn OAuthServer,
    ) -> Result<ValidatedAuthorizationRequest, OAuthConsentError> {
        let validated = server
            .validate_authorization_request(self.with_default_resource(config))
            .await?;

        Self::check_scopes(
            config,
            &validated.redirect_uri,
            validated.state.as_deref(),
            &validated.resource,
            &validated.scope,
        )?;

        Ok(validated)
    }

    fn check_scopes(
        config: &OAuthConfig,
        redirect_uri: &str,
        state: Option<&str>,
        resources: &[String],
        scopes: &ScopeSet,
    ) -> Result<(), OAuthConsentError> {
        let invalid_scope = || -> Result<(), OAuthConsentError> {
            let location =
                error_redirect_location(&config.issuer, redirect_uri, "invalid_scope", state)?;

            Err(OAuthConsentError::AuthorizationRedirectError { location })
        };

        let [resource] = resources else {
            return invalid_scope();
        };

        let Some(allowed) = config.scopes_for_resource(resource) else {
            return invalid_scope();
        };

        let valid = scopes
            .iter()
            .all(|scope| allowed.iter().any(|candidate| candidate == scope.as_str()));

        if !valid {
            return invalid_scope();
        }

        Ok(())
    }
}

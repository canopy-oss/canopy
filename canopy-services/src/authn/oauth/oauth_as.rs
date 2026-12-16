use std::sync::Arc;

use ::oauth_as::{
    AuthorizationError, AuthorizationRequest, AuthorizationResponse, AuthorizationServer, Client,
    ClientId, ConsentRecord, IssuedToken, ScopeSet, Storage, StorageError, UserApproval,
    ValidatedAuthorizationRequest,
};
use async_trait::async_trait;

use super::{OAuthServer, OAuthServerError};

impl From<AuthorizationError> for OAuthServerError {
    fn from(error: AuthorizationError) -> Self {
        match error {
            AuthorizationError::Redirect(redirect) => Self::Redirect {
                location: redirect.location(),
            },
            AuthorizationError::Direct(error) => Self::Direct(error),
        }
    }
}

impl From<StorageError> for OAuthServerError {
    fn from(error: StorageError) -> Self {
        Self::Internal(error.into())
    }
}

#[async_trait]
impl<S: Storage + Send + Sync + 'static> OAuthServer for AuthorizationServer<S> {
    async fn register_client(&self, client: Client) -> Result<(), OAuthServerError> {
        Ok(AuthorizationServer::register_client(self, client).await?)
    }

    async fn validate_authorization_request(
        &self,
        request: AuthorizationRequest<'static>,
    ) -> Result<ValidatedAuthorizationRequest, OAuthServerError> {
        Ok(AuthorizationServer::validate_authorization_request(self, &request).await?)
    }

    async fn record_consent(
        &self,
        client_id: &ClientId,
        subject: &str,
        scope: &ScopeSet,
        resource: &[String],
    ) -> Result<ConsentRecord, OAuthServerError> {
        Ok(
            AuthorizationServer::record_consent(self, client_id, subject, scope, resource, None)
                .await?,
        )
    }

    async fn issue_authorization_code(
        &self,
        request: &ValidatedAuthorizationRequest,
        subject: &str,
    ) -> Result<AuthorizationResponse, OAuthServerError> {
        Ok(AuthorizationServer::issue_authorization_code(
            self,
            UserApproval::granted(request, subject),
        )
        .await?)
    }

    async fn consents_for_subject(
        &self,
        subject: &str,
    ) -> Result<Vec<Arc<ConsentRecord>>, OAuthServerError> {
        Ok(AuthorizationServer::consents_for_subject(self, subject).await?)
    }

    async fn get_consent(
        &self,
        consent_id: &str,
    ) -> Result<Option<Arc<ConsentRecord>>, OAuthServerError> {
        Ok(self.store().get_consent(consent_id).await?)
    }

    async fn withdraw_consent(&self, consent_id: &str) -> Result<u64, OAuthServerError> {
        Ok(AuthorizationServer::withdraw_consent(self, consent_id).await?)
    }

    async fn introspect(
        &self,
        access_token: &str,
    ) -> Result<Option<Arc<IssuedToken>>, OAuthServerError> {
        Ok(AuthorizationServer::introspect(self, access_token).await?)
    }
}

use std::sync::Arc;

use canopy_protocol::McpScope;
use oauth_as::{ClientId, ProtectedResourceConfig, ProtectedResourceMetadata, ScopeSet};

use crate::authn::{AccountVerifier, AccountVerifierError};

use super::{ApiScope, CanopyOAuthSubject, OAuthConfig, OAuthServer, OAuthServerError};

#[derive(Debug, thiserror::Error)]
pub enum OAuthResourceError {
    #[error("invalid or expired access token")]
    InvalidToken,
    #[error("access token lacks required scope")]
    InsufficientScope,
    #[error("internal OAuth resource error: {0}")]
    Internal(#[source] anyhow::Error),
}

impl From<OAuthServerError> for OAuthResourceError {
    fn from(error: OAuthServerError) -> Self {
        Self::Internal(error.into())
    }
}

impl From<AccountVerifierError> for OAuthResourceError {
    fn from(error: AccountVerifierError) -> Self {
        Self::Internal(error.into())
    }
}

/// Authenticated principal resolved from an OAuth 2.1 Bearer access token.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuthenticatedOAuthPrincipal {
    pub subject: CanopyOAuthSubject,
    pub client_id: ClientId,
    pub scopes: ScopeSet,
    pub family_id: Option<String>,
    pub token_id: String,
}

/// Resource server verification service for OAuth 2.1 opaque Bearer tokens.
pub struct OAuthResourceService {
    config: OAuthConfig,
    server: Arc<dyn OAuthServer>,
    accounts: AccountVerifier,
    protected_resources: Vec<ProtectedResourceConfig>,
}

impl OAuthResourceService {
    pub fn new(
        config: OAuthConfig,
        server: Arc<dyn OAuthServer>,
        accounts: AccountVerifier,
    ) -> Self {
        Self {
            config,
            server,
            accounts,
            protected_resources: Vec::new(),
        }
    }

    /// Registers a protected resource configuration with this service.
    pub fn with_protected_resource(mut self, entry: ProtectedResourceConfig) -> Self {
        if let Some(existing) = self
            .protected_resources
            .iter_mut()
            .find(|registered| registered.resource == entry.resource)
        {
            *existing = entry;
        } else {
            self.protected_resources.push(entry);
        }

        self
    }

    #[tracing::instrument(skip_all, level = "debug", fields(scope = scope.as_str()))]
    pub async fn authenticate_api(
        &self,
        token: &str,
        scope: ApiScope,
    ) -> Result<crate::authn::AuthenticatedPrincipal, OAuthResourceError> {
        let resource = format!("{}/api", self.issuer());

        self.authenticate_bearer(token, &resource, &[scope.as_str()])
            .await
            .map(Into::into)
    }

    #[tracing::instrument(skip_all, level = "debug")]
    pub async fn authenticate_mcp(
        &self,
        token: &str,
    ) -> Result<crate::authn::AuthenticatedPrincipal, OAuthResourceError> {
        let resource = format!("{}/mcp", self.issuer());

        self.authenticate_bearer(token, &resource, &[McpScope::Access.as_str()])
            .await
            .map(Into::into)
    }

    pub fn issuer(&self) -> &str {
        &self.config.issuer
    }

    pub fn resource_metadata(&self, resource: &str) -> Option<ProtectedResourceMetadata> {
        self.protected_resources
            .iter()
            .find(|registered| registered.resource == resource)
            .map(ProtectedResourceMetadata::from_config)
    }

    pub fn resource_metadata_url(&self) -> String {
        format!(
            "{}{}",
            self.config.issuer,
            oauth_as::PROTECTED_RESOURCE_WELL_KNOWN_PATH
        )
    }

    pub fn api_resource_metadata_url(&self) -> String {
        let resource = format!("{}/api", self.config.issuer);

        format!(
            "{}{}",
            self.config.issuer,
            oauth_as::resource_metadata::well_known_path(&resource)
        )
    }

    pub fn well_known_paths(resource: &str) -> (&'static str, String) {
        (
            oauth_as::PROTECTED_RESOURCE_WELL_KNOWN_PATH,
            oauth_as::resource_metadata::well_known_path(resource),
        )
    }

    /// Authenticates an opaque Bearer token for `expected_resource` and verifies
    /// that the token covers `required_scopes` and belongs to an active tenant user.
    #[tracing::instrument(skip_all, level = "debug", fields(resource = expected_resource))]
    pub async fn authenticate_bearer(
        &self,
        token: &str,
        expected_resource: &str,
        required_scopes: &[&str],
    ) -> Result<AuthenticatedOAuthPrincipal, OAuthResourceError> {
        if token.is_empty() {
            return Err(OAuthResourceError::InvalidToken);
        }

        let issued = self
            .server
            .introspect(token)
            .await?
            .ok_or(OAuthResourceError::InvalidToken)?;

        if !issued.resource.iter().any(|r| r == expected_resource) {
            return Err(OAuthResourceError::InvalidToken);
        }

        let subject: CanopyOAuthSubject = issued
            .subject
            .as_deref()
            .ok_or(OAuthResourceError::InvalidToken)?
            .parse()
            .map_err(|_| OAuthResourceError::InvalidToken)?;

        let account = self
            .accounts
            .verify(subject.tenant_id, subject.user_id)
            .await?
            .ok_or(OAuthResourceError::InvalidToken)?;

        if !account.user.is_human() {
            return Err(OAuthResourceError::InvalidToken);
        }

        if !required_scopes
            .iter()
            .all(|scope| issued.scope.contains(scope))
        {
            return Err(OAuthResourceError::InsufficientScope);
        }

        Ok(AuthenticatedOAuthPrincipal {
            subject,
            client_id: issued.client_id.clone(),
            scopes: issued.scope.clone(),
            family_id: issued.family_id.clone(),
            token_id: hex::encode(aws_lc_rs::digest::digest(
                &aws_lc_rs::digest::SHA256,
                token.as_bytes(),
            )),
        })
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, SystemTime};

    use canopy_server_repositories::{
        tenant::{
            AuthConfig, MockTenantRepository, Tenant, TenantId, TenantOidcConfig, TenantSlug,
        },
        users::{MockUserRepository, User, UserId, UserRole, UserStatus},
    };
    use chrono::Utc;
    use oauth_as::{ClientId, IssuedToken, ScopeSet};
    use uuid::Uuid;

    use crate::authn::oauth::MockOAuthServer;

    use super::*;

    const ISSUER: &str = "https://canopy.example.com";
    const MCP_RESOURCE: &str = "https://canopy.example.com/mcp";

    fn tenant_id() -> TenantId {
        TenantId::from(Uuid::from_u128(1))
    }

    fn user_id() -> UserId {
        UserId::from(Uuid::from_u128(2))
    }

    fn sample_tenant(auth: AuthConfig) -> Tenant {
        Tenant {
            id: tenant_id(),
            slug: TenantSlug::try_from("acme".to_owned()).unwrap(),
            auth,
            root_plugin_instance: Uuid::nil().into(),
        }
    }

    fn oidc_auth() -> AuthConfig {
        AuthConfig::Oidc(TenantOidcConfig {
            issuer_url: "https://idp.example.com".into(),
            client_id: "canopy".into(),
            client_secret: "secret".into(),
            redirect_uri: "https://canopy.example.com/api/auth/callback".into(),
            max_age_seconds: None,
        })
    }

    fn sample_user(status: UserStatus) -> User {
        let now = Utc::now();

        User {
            id: user_id(),
            display_name: "Ada Lovelace".into(),
            status,
            role: UserRole::Member,
            revision: 1,
            details: canopy_server_repositories::users::UserDetails::Human(
                canopy_server_repositories::users::HumanDetails {
                    email: "ada@acme.example".into(),
                    email_verified: true,
                },
            ),
            created_at: now,
        }
    }

    fn test_config() -> OAuthConfig {
        OAuthConfig::builder(ISSUER)
            .allowed_resource(MCP_RESOURCE)
            .supported_scope("mcp:access")
            .default_scope("mcp:access")
            .build()
    }

    fn server_with_token(
        raw_token: &str,
        scopes: &str,
        resource: &str,
        active: bool,
    ) -> Arc<MockOAuthServer> {
        let expected_token = raw_token.to_owned();
        let now = SystemTime::now();

        let mut token = IssuedToken::new(
            raw_token,
            ClientId::new("https://client.example.com/oauth/client.json"),
            Some(CanopyOAuthSubject::new(tenant_id(), user_id()).to_string()),
            ScopeSet::parse(scopes).unwrap(),
            now,
            now + Duration::from_secs(900),
        );

        token.resource = vec![resource.to_owned()];

        let token = Arc::new(token);
        let mut server = MockOAuthServer::new();

        server.expect_introspect().returning(move |presented| {
            if active && presented == expected_token {
                Ok(Some(token.clone()))
            } else {
                Ok(None)
            }
        });

        Arc::new(server)
    }

    #[tokio::test]
    async fn api_tokens_are_resource_and_scope_bound() {
        let resource = format!("{ISSUER}/api");
        let mut users = MockUserRepository::new();
        let mut tenants = MockTenantRepository::new();

        users
            .expect_get()
            .returning(|_, _| Ok(Some(sample_user(UserStatus::Active))));

        tenants
            .expect_get()
            .returning(|_| Ok(Some(sample_tenant(oidc_auth()))));

        let accounts = AccountVerifier::new(Arc::new(users), Arc::new(tenants));

        for (granted, denied) in [
            (ApiScope::Read, ApiScope::Write),
            (ApiScope::Write, ApiScope::Read),
        ] {
            let service = OAuthResourceService::new(
                test_config(),
                server_with_token("token", granted.as_str(), &resource, true),
                accounts.clone(),
            );

            assert!(service.authenticate_api("token", granted).await.is_ok());

            assert!(matches!(
                service.authenticate_api("token", denied).await,
                Err(OAuthResourceError::InsufficientScope)
            ));

            assert!(matches!(
                service
                    .authenticate_bearer("token", MCP_RESOURCE, &[])
                    .await,
                Err(OAuthResourceError::InvalidToken)
            ));
        }
    }

    #[tokio::test]
    async fn authenticates_valid_token() {
        let server = server_with_token("opaque-token", "mcp:access mcp:read", MCP_RESOURCE, true);

        let mut users = MockUserRepository::new();

        users
            .expect_get()
            .returning(|_, _| Ok(Some(sample_user(UserStatus::Active))));

        let mut tenants = MockTenantRepository::new();

        tenants
            .expect_get()
            .returning(|_| Ok(Some(sample_tenant(oidc_auth()))));

        let service = OAuthResourceService::new(
            test_config(),
            server,
            AccountVerifier::new(Arc::new(users), Arc::new(tenants)),
        );

        let principal = service
            .authenticate_bearer("opaque-token", MCP_RESOURCE, &["mcp:access"])
            .await
            .unwrap();

        assert_eq!(
            principal.subject,
            CanopyOAuthSubject::new(tenant_id(), user_id())
        );
        assert!(principal.scopes.contains("mcp:access"));

        assert!(matches!(
            service
                .authenticate_api("opaque-token", ApiScope::Read)
                .await,
            Err(OAuthResourceError::InvalidToken)
        ));
    }

    #[tokio::test]
    async fn rejects_missing_required_scope_with_insufficient_scope() {
        let server = server_with_token("narrow-token", "mcp:read", MCP_RESOURCE, true);

        let mut users = MockUserRepository::new();

        users
            .expect_get()
            .returning(|_, _| Ok(Some(sample_user(UserStatus::Active))));

        let mut tenants = MockTenantRepository::new();

        tenants
            .expect_get()
            .returning(|_| Ok(Some(sample_tenant(oidc_auth()))));

        let service = OAuthResourceService::new(
            test_config(),
            server,
            AccountVerifier::new(Arc::new(users), Arc::new(tenants)),
        );

        assert!(matches!(
            service
                .authenticate_bearer("narrow-token", MCP_RESOURCE, &["mcp:access"])
                .await,
            Err(OAuthResourceError::InsufficientScope)
        ));
    }

    #[tokio::test]
    async fn rejects_inactive_token_wrong_resource_inactive_user_and_disabled_tenant() {
        let cases = [
            (false, MCP_RESOURCE, oidc_auth(), UserStatus::Active),
            (
                true,
                "https://canopy.example.com/api",
                oidc_auth(),
                UserStatus::Active,
            ),
            (true, MCP_RESOURCE, AuthConfig::Disabled, UserStatus::Active),
            (true, MCP_RESOURCE, oidc_auth(), UserStatus::Inactive),
        ];

        for (active, resource, auth, status) in cases {
            let server = server_with_token("tok", "mcp:access", resource, active);

            let mut users = MockUserRepository::new();

            users
                .expect_get()
                .returning(move |_, _| Ok(Some(sample_user(status))));

            let mut tenants = MockTenantRepository::new();

            tenants
                .expect_get()
                .returning(move |_| Ok(Some(sample_tenant(auth.clone()))));

            let service = OAuthResourceService::new(
                test_config(),
                server,
                AccountVerifier::new(Arc::new(users), Arc::new(tenants)),
            );

            assert!(matches!(
                service
                    .authenticate_bearer("tok", MCP_RESOURCE, &["mcp:access"])
                    .await,
                Err(OAuthResourceError::InvalidToken)
            ));
        }
    }

    #[test]
    fn registers_protected_resources_and_builds_metadata() {
        let server = Arc::new(MockOAuthServer::new());
        let config = test_config();
        let mcp = config.protected_resource_config(MCP_RESOURCE, Some(vec!["mcp:access".into()]));
        let api = config.protected_resource_config(
            "https://canopy.example.com/api",
            Some(vec!["api:read".into(), "api:write".into()]),
        );

        let service = OAuthResourceService::new(
            config,
            server,
            AccountVerifier::new(
                Arc::new(MockUserRepository::new()),
                Arc::new(MockTenantRepository::new()),
            ),
        )
        .with_protected_resource(mcp)
        .with_protected_resource(api);

        assert_eq!(
            service.resource_metadata_url(),
            "https://canopy.example.com/.well-known/oauth-protected-resource"
        );

        let mcp_meta = service.resource_metadata(MCP_RESOURCE).unwrap();

        assert_eq!(mcp_meta.resource, MCP_RESOURCE);
        assert_eq!(mcp_meta.scopes_supported, Some(vec!["mcp:access".into()]));

        assert!(
            service
                .resource_metadata("https://canopy.example.com/unknown")
                .is_none()
        );
    }
}

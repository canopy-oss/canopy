use std::sync::Arc;

use canopy_server_repositories::{
    tenant::{AuthConfig, TenantRepository, TenantRepositoryError},
    users::{UserRepository, UserRepositoryError, UserStatus},
};
use oauth_as::ProtectedResourceConfig;

use super::{CanopyOAuthSubject, OAuthConfig, OAuthServer, OAuthServerError};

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

impl From<UserRepositoryError> for OAuthResourceError {
    fn from(error: UserRepositoryError) -> Self {
        Self::Internal(error.into())
    }
}

impl From<TenantRepositoryError> for OAuthResourceError {
    fn from(error: TenantRepositoryError) -> Self {
        Self::Internal(error.into())
    }
}

/// Authenticated principal resolved from an OAuth 2.1 Bearer access token.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuthenticatedOAuthPrincipal {
    pub subject: CanopyOAuthSubject,
    pub client_id: String,
    pub scopes: Vec<String>,
}

/// Resource server verification service for OAuth 2.1 opaque Bearer tokens.
pub struct OAuthResourceService {
    config: OAuthConfig,
    server: Arc<dyn OAuthServer>,
    user_repository: Arc<dyn UserRepository>,
    tenant_repository: Arc<dyn TenantRepository>,
}

impl OAuthResourceService {
    pub fn new(
        config: OAuthConfig,
        server: Arc<dyn OAuthServer>,
        user_repository: Arc<dyn UserRepository>,
        tenant_repository: Arc<dyn TenantRepository>,
    ) -> Self {
        Self {
            config,
            server,
            user_repository,
            tenant_repository,
        }
    }

    pub fn issuer(&self) -> &str {
        &self.config.issuer
    }

    pub fn protected_resource_config(
        &self,
        resource: impl Into<String>,
        scopes_supported: Option<Vec<String>>,
    ) -> ProtectedResourceConfig {
        self.config
            .protected_resource_config(resource, scopes_supported)
    }

    /// Authenticates an opaque Bearer token for `expected_resource` and verifies
    /// that the token covers `required_scopes` and belongs to an active tenant user.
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

        let tenant = self
            .tenant_repository
            .get(subject.tenant_id)
            .await?
            .ok_or(OAuthResourceError::InvalidToken)?;

        if matches!(tenant.auth, AuthConfig::Disabled) {
            return Err(OAuthResourceError::InvalidToken);
        }

        let active_user = self
            .user_repository
            .get(subject.tenant_id, subject.user_id)
            .await?
            .is_some_and(|user| user.status == UserStatus::Active);

        if !active_user {
            return Err(OAuthResourceError::InvalidToken);
        }

        if !required_scopes
            .iter()
            .all(|scope| issued.scope.contains(scope))
        {
            return Err(OAuthResourceError::InsufficientScope);
        }

        let scopes = issued
            .scope
            .iter()
            .map(|scope| scope.as_str().to_owned())
            .collect();

        Ok(AuthenticatedOAuthPrincipal {
            subject,
            client_id: issued.client_id.as_str().to_owned(),
            scopes,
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
        users::{MockUserRepository, Profile, User, UserId, UserRole, UserStatus},
    };
    use chrono::Utc;
    use oauth_as::{AuthorizationServer, ClientId, IssuedToken, MemoryStorage, ScopeSet, Storage};
    use uuid::Uuid;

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
            root_plugin_instance: None,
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
            status,
            role: UserRole::Member,
            revision: 1,
            profile: Profile {
                display_name: "Ada Lovelace".into(),
                email: "ada@acme.example".into(),
                email_verified: true,
                avatar_url: None,
            },
            created_at: now,
            profile_synced_at: now,
        }
    }

    fn test_config() -> OAuthConfig {
        OAuthConfig::builder(ISSUER)
            .allowed_resource(MCP_RESOURCE)
            .supported_scope("mcp:access")
            .default_scope("mcp:access")
            .build()
    }

    async fn server_with_token(
        raw_token: &str,
        scopes: &str,
        resource: &str,
        expires_at: SystemTime,
    ) -> Arc<AuthorizationServer<MemoryStorage>> {
        let config = test_config();
        let store = MemoryStorage::new();
        let now = SystemTime::now();

        let mut token = IssuedToken::new(
            raw_token,
            ClientId::new("https://client.example.com/oauth/client.json"),
            Some(CanopyOAuthSubject::new(tenant_id(), user_id()).to_string()),
            ScopeSet::parse(scopes).unwrap(),
            now,
            expires_at,
        );

        token.resource = vec![resource.to_owned()];

        let outcome = store.put_token(token).await.unwrap();
        assert!(outcome.is_applied());

        Arc::new(AuthorizationServer::new(config.to_server_config(), store))
    }

    #[tokio::test]
    async fn authenticates_valid_token() {
        let server = server_with_token(
            "opaque-token",
            "mcp:access mcp:read",
            MCP_RESOURCE,
            SystemTime::now() + Duration::from_secs(900),
        )
        .await;

        let mut users = MockUserRepository::new();

        users
            .expect_get()
            .returning(|_, _| Ok(Some(sample_user(UserStatus::Active))));

        let mut tenants = MockTenantRepository::new();

        tenants
            .expect_get()
            .returning(|_| Ok(Some(sample_tenant(oidc_auth()))));

        let service =
            OAuthResourceService::new(test_config(), server, Arc::new(users), Arc::new(tenants));

        let principal = service
            .authenticate_bearer("opaque-token", MCP_RESOURCE, &["mcp:access"])
            .await
            .unwrap();

        assert_eq!(
            principal.subject,
            CanopyOAuthSubject::new(tenant_id(), user_id())
        );
        assert!(principal.scopes.contains(&"mcp:access".to_owned()));
    }

    #[tokio::test]
    async fn rejects_missing_required_scope_with_insufficient_scope() {
        let server = server_with_token(
            "narrow-token",
            "mcp:read",
            MCP_RESOURCE,
            SystemTime::now() + Duration::from_secs(900),
        )
        .await;

        let mut users = MockUserRepository::new();

        users
            .expect_get()
            .returning(|_, _| Ok(Some(sample_user(UserStatus::Active))));

        let mut tenants = MockTenantRepository::new();

        tenants
            .expect_get()
            .returning(|_| Ok(Some(sample_tenant(oidc_auth()))));

        let service =
            OAuthResourceService::new(test_config(), server, Arc::new(users), Arc::new(tenants));

        assert!(matches!(
            service
                .authenticate_bearer("narrow-token", MCP_RESOURCE, &["mcp:access"])
                .await,
            Err(OAuthResourceError::InsufficientScope)
        ));
    }

    #[tokio::test]
    async fn rejects_expired_wrong_resource_inactive_user_and_disabled_tenant() {
        let now = SystemTime::now();

        let cases = [
            (
                now - Duration::from_secs(1),
                MCP_RESOURCE,
                oidc_auth(),
                UserStatus::Active,
            ),
            (
                now + Duration::from_secs(900),
                "https://canopy.example.com/api",
                oidc_auth(),
                UserStatus::Active,
            ),
            (
                now + Duration::from_secs(900),
                MCP_RESOURCE,
                AuthConfig::Disabled,
                UserStatus::Active,
            ),
            (
                now + Duration::from_secs(900),
                MCP_RESOURCE,
                oidc_auth(),
                UserStatus::Inactive,
            ),
        ];

        for (expires_at, resource, auth, status) in cases {
            let server = server_with_token("tok", "mcp:access", resource, expires_at).await;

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
                Arc::new(users),
                Arc::new(tenants),
            );

            assert!(matches!(
                service
                    .authenticate_bearer("tok", MCP_RESOURCE, &["mcp:access"])
                    .await,
                Err(OAuthResourceError::InvalidToken)
            ));
        }
    }
}

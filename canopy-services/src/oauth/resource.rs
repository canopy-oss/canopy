use std::sync::Arc;

use canopy_server_repositories::{
    oauth::OAuthRepository,
    tenant::{AuthConfig, TenantRepository},
    users::{UserRepository, UserStatus},
};
use chrono::{Duration, Utc};

use super::{AuthenticatedOAuthPrincipal, OAuthError, ResourceUri, ScopeSet, tokens::Secret};

const LAST_USED_UPDATE_INTERVAL_SECONDS: i64 = 300;

/// Resource server verification service for OAuth 2.1 opaque Bearer tokens.
pub struct OAuthResourceService {
    issuer: String,
    oauth_repository: Arc<dyn OAuthRepository>,
    user_repository: Arc<dyn UserRepository>,
    tenant_repository: Arc<dyn TenantRepository>,
}

impl OAuthResourceService {
    pub fn new(
        issuer: impl Into<String>,
        oauth_repository: Arc<dyn OAuthRepository>,
        user_repository: Arc<dyn UserRepository>,
        tenant_repository: Arc<dyn TenantRepository>,
    ) -> Self {
        Self {
            issuer: issuer.into().trim_end_matches('/').to_owned(),
            oauth_repository,
            user_repository,
            tenant_repository,
        }
    }

    pub fn issuer(&self) -> &str {
        &self.issuer
    }

    pub fn mcp_resource(&self) -> String {
        format!("{}/mcp", self.issuer)
    }

    pub fn mcp_scopes(&self) -> &'static [&'static str] {
        &["mcp:access"]
    }

    /// Authenticates an opaque Bearer token for `expected_resource` and verifies
    /// that the intersection of token scopes and grant scopes covers `required_scopes`.
    pub async fn authenticate_bearer(
        &self,
        token: &str,
        expected_resource: &str,
        required_scopes: &[&str],
    ) -> Result<AuthenticatedOAuthPrincipal, OAuthError> {
        if token.is_empty() {
            return Err(OAuthError::InvalidToken);
        }

        let token_hash = Secret::from_raw(token).sha256_hex();

        let (access_token, grant) = self
            .oauth_repository
            .find_access_token_by_hash(&token_hash)
            .await?
            .ok_or(OAuthError::InvalidToken)?;

        let now = Utc::now();

        let expected_resource = expected_resource
            .parse::<ResourceUri>()
            .map_err(|_| OAuthError::InvalidToken)?;

        if access_token.expires_at <= now
            || grant.revoked_at.is_some()
            || grant.resource != expected_resource.as_str()
        {
            return Err(OAuthError::InvalidToken);
        }

        let tenant = self
            .tenant_repository
            .get(grant.tenant_id)
            .await?
            .ok_or(OAuthError::InvalidToken)?;

        if matches!(tenant.auth, AuthConfig::Disabled) {
            return Err(OAuthError::InvalidToken);
        }

        let active_user = self
            .user_repository
            .get(grant.tenant_id, grant.user_id)
            .await?
            .is_some_and(|user| user.status == UserStatus::Active);

        if !active_user {
            return Err(OAuthError::InvalidToken);
        }

        // Effective scopes are always the intersection of the token's scopes and its grant's scopes.
        let effective_scopes =
            ScopeSet::from_vec(access_token.scopes).intersect(&ScopeSet::from_vec(grant.scopes));

        if !effective_scopes.contains_all(required_scopes) {
            return Err(OAuthError::InsufficientScope);
        }

        let stale_before = now - Duration::seconds(LAST_USED_UPDATE_INTERVAL_SECONDS);

        if grant
            .last_used_at
            .is_none_or(|last_used| last_used < stale_before)
        {
            let _ = self
                .oauth_repository
                .touch_grant_last_used_if_stale(grant.id, now, stale_before)
                .await;
        }

        Ok(AuthenticatedOAuthPrincipal {
            grant_id: grant.id,
            tenant_id: grant.tenant_id,
            user_id: grant.user_id,
            client_id: grant.client_id,
            scopes: effective_scopes.into_vec(),
        })
    }
}

#[cfg(test)]
mod tests {
    use canopy_server_repositories::{
        oauth::{
            MockOAuthRepository, OAuthAccessToken, OAuthGrant, OAuthGrantId, OAuthRepositoryError,
        },
        tenant::{
            AuthConfig, MockTenantRepository, Tenant, TenantId, TenantOidcConfig, TenantSlug,
        },
        users::{MockUserRepository, Profile, User, UserId, UserRole, UserStatus},
    };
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

    fn sample_token_and_grant(
        raw_token: &str,
        token_scopes: Vec<&str>,
        grant_scopes: Vec<&str>,
        expires_at: chrono::DateTime<Utc>,
        revoked_at: Option<chrono::DateTime<Utc>>,
        last_used_at: Option<chrono::DateTime<Utc>>,
    ) -> (OAuthAccessToken, OAuthGrant) {
        let now = Utc::now();
        let grant_id = OAuthGrantId::new();

        let token = OAuthAccessToken {
            id: Uuid::new_v4(),
            grant_id,
            token_hash: Secret::from_raw(raw_token).sha256_hex(),
            scopes: token_scopes.into_iter().map(ToOwned::to_owned).collect(),
            created_at: now,
            expires_at,
        };

        let grant = OAuthGrant {
            id: grant_id,
            tenant_id: tenant_id(),
            user_id: user_id(),
            client_id: "https://client.example.com/oauth/client.json".into(),
            client_name: "Test Client".into(),
            resource: MCP_RESOURCE.into(),
            scopes: grant_scopes.into_iter().map(ToOwned::to_owned).collect(),
            created_at: now,
            last_used_at,
            revoked_at,
        };

        (token, grant)
    }

    #[tokio::test]
    async fn authenticates_valid_token_and_intersects_scopes() {
        let now = Utc::now();

        let (token, grant) = sample_token_and_grant(
            "opaque-token",
            vec!["mcp:access", "extra:scope"],
            vec!["mcp:access", "mcp:read"],
            now + Duration::minutes(15),
            None,
            Some(now - Duration::minutes(10)),
        );

        let mut oauth_repo = MockOAuthRepository::new();

        oauth_repo
            .expect_find_access_token_by_hash()
            .returning(move |_| Ok(Some((token.clone(), grant.clone()))));

        oauth_repo
            .expect_touch_grant_last_used_if_stale()
            .times(1)
            .returning(|_, _, _| Ok(()));

        let mut users = MockUserRepository::new();

        users
            .expect_get()
            .returning(|_, _| Ok(Some(sample_user(UserStatus::Active))));

        let mut tenants = MockTenantRepository::new();

        tenants
            .expect_get()
            .returning(|_| Ok(Some(sample_tenant(oidc_auth()))));

        let service = OAuthResourceService::new(
            ISSUER,
            Arc::new(oauth_repo),
            Arc::new(users),
            Arc::new(tenants),
        );

        let principal = service
            .authenticate_bearer("opaque-token", MCP_RESOURCE, &["mcp:access"])
            .await
            .unwrap();

        assert_eq!(principal.tenant_id, tenant_id());
        assert_eq!(principal.user_id, user_id());
        assert_eq!(principal.scopes, vec!["mcp:access"]);
    }

    #[tokio::test]
    async fn skips_last_used_write_when_recently_touched() {
        let now = Utc::now();

        let (token, grant) = sample_token_and_grant(
            "fresh-token",
            vec!["mcp:access"],
            vec!["mcp:access"],
            now + Duration::minutes(15),
            None,
            Some(now - Duration::seconds(30)),
        );

        let mut oauth_repo = MockOAuthRepository::new();

        oauth_repo
            .expect_find_access_token_by_hash()
            .returning(move |_| Ok(Some((token.clone(), grant.clone()))));

        oauth_repo.expect_touch_grant_last_used_if_stale().times(0);

        let mut users = MockUserRepository::new();

        users
            .expect_get()
            .returning(|_, _| Ok(Some(sample_user(UserStatus::Active))));

        let mut tenants = MockTenantRepository::new();

        tenants
            .expect_get()
            .returning(|_| Ok(Some(sample_tenant(oidc_auth()))));

        let service = OAuthResourceService::new(
            ISSUER,
            Arc::new(oauth_repo),
            Arc::new(users),
            Arc::new(tenants),
        );

        assert!(
            service
                .authenticate_bearer("fresh-token", MCP_RESOURCE, &["mcp:access"])
                .await
                .is_ok()
        );
    }

    #[tokio::test]
    async fn rejects_missing_required_scope_with_insufficient_scope() {
        let now = Utc::now();

        let (token, grant) = sample_token_and_grant(
            "narrow-token",
            vec!["mcp:read"],
            vec!["mcp:access", "mcp:read"],
            now + Duration::minutes(15),
            None,
            Some(now),
        );

        let mut oauth_repo = MockOAuthRepository::new();

        oauth_repo
            .expect_find_access_token_by_hash()
            .returning(move |_| Ok(Some((token.clone(), grant.clone()))));

        let mut users = MockUserRepository::new();

        users
            .expect_get()
            .returning(|_, _| Ok(Some(sample_user(UserStatus::Active))));

        let mut tenants = MockTenantRepository::new();

        tenants
            .expect_get()
            .returning(|_| Ok(Some(sample_tenant(oidc_auth()))));

        let service = OAuthResourceService::new(
            ISSUER,
            Arc::new(oauth_repo),
            Arc::new(users),
            Arc::new(tenants),
        );

        assert!(matches!(
            service
                .authenticate_bearer("narrow-token", MCP_RESOURCE, &["mcp:access"])
                .await,
            Err(OAuthError::InsufficientScope)
        ));
    }

    #[tokio::test]
    async fn rejects_expired_revoked_wrong_resource_inactive_user_and_disabled_tenant() {
        let now = Utc::now();

        let cases = [
            (
                sample_token_and_grant(
                    "tok",
                    vec!["mcp:access"],
                    vec!["mcp:access"],
                    now - Duration::seconds(1),
                    None,
                    Some(now),
                ),
                MCP_RESOURCE,
                oidc_auth(),
                UserStatus::Active,
            ),
            (
                sample_token_and_grant(
                    "tok",
                    vec!["mcp:access"],
                    vec!["mcp:access"],
                    now + Duration::minutes(15),
                    Some(now),
                    Some(now),
                ),
                MCP_RESOURCE,
                oidc_auth(),
                UserStatus::Active,
            ),
            (
                sample_token_and_grant(
                    "tok",
                    vec!["mcp:access"],
                    vec!["mcp:access"],
                    now + Duration::minutes(15),
                    None,
                    Some(now),
                ),
                "https://canopy.example.com/api",
                oidc_auth(),
                UserStatus::Active,
            ),
            (
                sample_token_and_grant(
                    "tok",
                    vec!["mcp:access"],
                    vec!["mcp:access"],
                    now + Duration::minutes(15),
                    None,
                    Some(now),
                ),
                MCP_RESOURCE,
                AuthConfig::Disabled,
                UserStatus::Active,
            ),
            (
                sample_token_and_grant(
                    "tok",
                    vec!["mcp:access"],
                    vec!["mcp:access"],
                    now + Duration::minutes(15),
                    None,
                    Some(now),
                ),
                MCP_RESOURCE,
                oidc_auth(),
                UserStatus::Inactive,
            ),
        ];

        for ((token, grant), resource, auth, status) in cases {
            let mut oauth_repo = MockOAuthRepository::new();

            oauth_repo
                .expect_find_access_token_by_hash()
                .returning(move |_| Ok(Some((token.clone(), grant.clone()))));

            let mut users = MockUserRepository::new();

            users
                .expect_get()
                .returning(move |_, _| Ok(Some(sample_user(status))));

            let mut tenants = MockTenantRepository::new();

            tenants
                .expect_get()
                .returning(move |_| Ok(Some(sample_tenant(auth.clone()))));

            let service = OAuthResourceService::new(
                ISSUER,
                Arc::new(oauth_repo),
                Arc::new(users),
                Arc::new(tenants),
            );

            assert!(matches!(
                service
                    .authenticate_bearer("tok", resource, &["mcp:access"])
                    .await,
                Err(OAuthError::InvalidToken)
            ));
        }
    }

    #[tokio::test]
    async fn propagates_repository_failures_as_internal_errors() {
        let mut oauth_repo = MockOAuthRepository::new();

        oauth_repo
            .expect_find_access_token_by_hash()
            .returning(|_| {
                Err(OAuthRepositoryError::EngineError(anyhow::anyhow!(
                    "db down"
                )))
            });

        let service = OAuthResourceService::new(
            ISSUER,
            Arc::new(oauth_repo),
            Arc::new(MockUserRepository::new()),
            Arc::new(MockTenantRepository::new()),
        );

        assert!(matches!(
            service
                .authenticate_bearer("tok", MCP_RESOURCE, &["mcp:access"])
                .await,
            Err(OAuthError::Internal(_))
        ));
    }
}

use std::{marker::PhantomData, ops::Deref, sync::Arc};

use crate::routes::{ApiError, auth::cookies::AuthCookies};
use axum::{
    extract::FromRequestParts,
    http::{StatusCode, header, request::Parts},
};
use axum_extra::extract::cookie::CookieJar;
use canopy_server_repositories::{session::Session, tenant::TenantId, users::UserId};
use canopy_services::{
    authn::oauth::ApiScope,
    authn::{AuthenticatedPrincipal, BearerAuthError, BearerAuthService, SessionService},
};

/// Tenant slug extracted from a `/t/{tenant}/...` nested route prefix.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ScopedTenantSlug(pub String);

pub(crate) struct AuthenticatedSession(Session);

impl AuthenticatedSession {
    pub(crate) fn session(&self) -> &Session {
        &self.0
    }

    pub(crate) fn tenant_id(&self) -> TenantId {
        self.0.tenant_id
    }

    pub(crate) fn user_id(&self) -> UserId {
        self.0.user_id
    }

    pub(crate) fn id(&self) -> uuid::Uuid {
        self.0.id
    }

    pub(crate) fn principal(&self) -> AuthenticatedPrincipal {
        AuthenticatedPrincipal::session(self.tenant_id(), self.user_id(), self.id())
    }
}

impl<S: Send + Sync> FromRequestParts<S> for AuthenticatedSession {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, ApiError> {
        if parts.headers.contains_key(header::AUTHORIZATION) {
            return Err(unauthorized());
        }

        if !parts.method.is_safe()
            && let Some(origins) = parts
                .extensions
                .get::<crate::routes::extractors::origin::RequestOrigins>()
                .cloned()
        {
            crate::routes::extractors::origin::VerifiedOrigin::from_request_parts(parts, &origins)
                .await?;
        }

        let policy = parts
            .extensions
            .get::<AuthCookies>()
            .copied()
            .unwrap_or_default();

        let ScopedTenantSlug(slug) = parts
            .extensions
            .get::<ScopedTenantSlug>()
            .cloned()
            .ok_or_else(unauthorized)?;

        let cookies = CookieJar::from_headers(&parts.headers);

        let service = parts
            .extensions
            .get::<Arc<SessionService>>()
            .ok_or_else(ApiError::unavailable)?;

        let cookie = cookies
            .get(policy.session_name())
            .ok_or_else(unauthorized)?;

        let session = service.verify_for_tenant(cookie.value(), &slug).await?;
        let authenticated = Self(session);

        record_principal_on_span(&authenticated.principal());

        Ok(authenticated)
    }
}

pub(crate) trait RequiredApiScope: Send + Sync {
    const SCOPE: ApiScope;
}

pub(crate) struct ApiRead;
pub(crate) struct ApiWrite;
pub(crate) struct ApiAdminRead;
pub(crate) struct ApiAdminWrite;

impl RequiredApiScope for ApiRead {
    const SCOPE: ApiScope = ApiScope::Read;
}

impl RequiredApiScope for ApiWrite {
    const SCOPE: ApiScope = ApiScope::Write;
}

impl RequiredApiScope for ApiAdminRead {
    const SCOPE: ApiScope = ApiScope::AdminRead;
}

impl RequiredApiScope for ApiAdminWrite {
    const SCOPE: ApiScope = ApiScope::AdminWrite;
}

pub(crate) struct ApiPrincipal<R: RequiredApiScope> {
    principal: AuthenticatedPrincipal,
    _scope: PhantomData<R>,
}

impl<R: RequiredApiScope> ApiPrincipal<R> {
    fn new(principal: AuthenticatedPrincipal) -> Self {
        Self {
            principal,
            _scope: PhantomData,
        }
    }
}

impl<R: RequiredApiScope> Deref for ApiPrincipal<R> {
    type Target = AuthenticatedPrincipal;

    fn deref(&self) -> &Self::Target {
        &self.principal
    }
}

impl<S: Send + Sync, R: RequiredApiScope> FromRequestParts<S> for ApiPrincipal<R> {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, ApiError> {
        let scope = R::SCOPE;
        let bearer_service = parts.extensions.get::<Arc<BearerAuthService>>().cloned();
        let mut headers = parts.headers.get_all(header::AUTHORIZATION).iter();

        let Some(value) = headers.next() else {
            return match AuthenticatedSession::from_request_parts(parts, state).await {
                Ok(session) => Ok(Self::new(session.principal())),
                Err(error) => Err(match bearer_service.as_deref() {
                    Some(service) => {
                        error.with_www_authenticate(bearer_challenge(service, None, scope))
                    }
                    None => error,
                }),
            };
        };

        let service = bearer_service.as_deref().ok_or_else(unauthorized)?;

        let Some((scheme, token)) = value.to_str().ok().and_then(|v| v.split_once(' ')) else {
            return Err(unauthorized().with_www_authenticate(bearer_challenge(
                service,
                Some("invalid_token"),
                scope,
            )));
        };

        if headers.next().is_some()
            || !scheme.eq_ignore_ascii_case("bearer")
            || token.is_empty()
            || token.chars().any(char::is_whitespace)
        {
            return Err(unauthorized().with_www_authenticate(bearer_challenge(
                service,
                Some("invalid_token"),
                scope,
            )));
        }

        service
            .authenticate_api(token, scope)
            .await
            .map(|principal| {
                record_principal_on_span(&principal);

                Self::new(principal)
            })
            .map_err(|error| match error {
                BearerAuthError::InvalidToken => unauthorized()
                    .with_www_authenticate(bearer_challenge(service, Some("invalid_token"), scope)),
                BearerAuthError::InsufficientScope => {
                    ApiError::new(StatusCode::FORBIDDEN, "Insufficient scope")
                        .with_www_authenticate(bearer_challenge(
                            service,
                            Some("insufficient_scope"),
                            scope,
                        ))
                }
                BearerAuthError::Internal(error) => {
                    tracing::error!(%error, "bearer authentication failed");

                    ApiError::unavailable()
                }
            })
    }
}

fn bearer_challenge(service: &BearerAuthService, error: Option<&str>, scope: ApiScope) -> String {
    let metadata_url = service.api_resource_metadata_url();
    let scope = scope.as_str();

    match error {
        Some(code) => {
            format!(
                "Bearer error=\"{code}\", resource_metadata=\"{metadata_url}\", scope=\"{scope}\""
            )
        }
        None => format!("Bearer resource_metadata=\"{metadata_url}\", scope=\"{scope}\""),
    }
}

fn record_principal_on_span(principal: &AuthenticatedPrincipal) {
    let span = tracing::Span::current();

    span.record("tenant_id", tracing::field::display(principal.tenant_id));
    span.record("user_id", tracing::field::display(principal.user_id));
    span.record("auth", principal.authentication.kind());
}

fn unauthorized() -> ApiError {
    canopy_services::authn::AuthenticationServiceError::InvalidSessionToken.into()
}

#[cfg(test)]
pub(in crate::routes) mod tests {
    use canopy_server_repositories::{
        session::MockSessionRepository,
        tenant::{AuthConfig, MockTenantRepository, Tenant, TenantOidcConfig},
        users::{MockUserRepository, User, UserRole, UserStatus},
    };
    use canopy_services::authn::AccountVerifier;
    use chrono::{Duration, Utc};
    use uuid::Uuid;

    use super::*;

    pub(in crate::routes) fn cookie(id: Uuid) -> String {
        format!("__Secure-canopy_session={}{}", "x".repeat(11), id.simple())
    }

    pub(in crate::routes) fn scoped_tenant() -> ScopedTenantSlug {
        ScopedTenantSlug("acme".into())
    }

    pub(in crate::routes) fn verifier() -> Arc<SessionService> {
        let mut repo = MockSessionRepository::new();

        repo.expect_find().returning(|hash| {
            let now = Utc::now();

            let Some(user_id) = [2, 4, 5].into_iter().map(Uuid::from_u128).find(|id| {
                let token = cookie(*id);

                canopy_services::authn::session_hash(token.split_once('=').unwrap().1) == hash
            }) else {
                return Ok(None);
            };

            Ok(Some(Session {
                id: Uuid::from_u128(8),
                tenant_id: Uuid::from_u128(1).into(),
                user_id: user_id.into(),
                token_hash: hash.to_vec(),
                identity_provider_issuer: String::new(),
                authenticated_at: now,
                created_at: now,
                expires_at: now + Duration::hours(1),
                revoked_at: None,
            }))
        });

        repo.expect_extend().returning(|_, _| Ok(()));

        let mut users = MockUserRepository::new();

        users.expect_get().returning(|_, id| {
            let now = Utc::now();

            Ok(Some(User {
                id,
                display_name: "Alice".into(),
                status: UserStatus::Active,
                role: UserRole::Member,
                revision: 1,
                details: canopy_server_repositories::users::UserDetails::Human(
                    canopy_server_repositories::users::HumanDetails {
                        email: "alice@example.com".into(),
                        email_verified: true,
                    },
                ),
                created_at: now,
            }))
        });

        let mut tenants = MockTenantRepository::new();

        tenants.expect_get().returning(|id| {
            Ok(Some(Tenant {
                id,
                slug: "acme".parse().unwrap(),
                root_plugin_instance: uuid::Uuid::nil().into(),
                auth: AuthConfig::Oidc(TenantOidcConfig {
                    issuer_url: "https://idp.example".into(),
                    client_id: "canopy".into(),
                    client_secret: "secret".into(),
                    redirect_uri: "https://canopy.example/api/auth/callback".into(),
                    max_age_seconds: None,
                }),
            }))
        });

        Arc::new(
            SessionService::new(
                Arc::new(repo),
                canopy_services::authn::AccountVerifier::new(Arc::new(users), Arc::new(tenants)),
                canopy_services::authn::SessionConfig::default(),
            )
            .unwrap(),
        )
    }

    #[tokio::test]
    async fn bearer_never_falls_back_to_cookie_or_authorizes_consent() {
        let cookie = cookie(Uuid::from_u128(2));

        let (mut parts, _) = axum::http::Request::builder()
            .header(header::COOKIE, &cookie)
            .extension(verifier())
            .extension(scoped_tenant())
            .body(())
            .unwrap()
            .into_parts();

        assert!(
            ApiPrincipal::<ApiRead>::from_request_parts(&mut parts, &())
                .await
                .is_ok()
        );

        parts
            .headers
            .insert(header::AUTHORIZATION, "Bearer invalid".parse().unwrap());

        assert!(
            AuthenticatedSession::from_request_parts(&mut parts, &())
                .await
                .is_err()
        );

        assert!(
            ApiPrincipal::<ApiRead>::from_request_parts(&mut parts, &())
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn api_bearer_errors_include_rfc_www_authenticate_challenges() {
        use axum::response::IntoResponse;
        use canopy_services::authn::oauth::{
            CanopyOAuthSubject, MockOAuthServer, OAuthConfig, OAuthResourceService,
        };
        use oauth_as::{ClientId, IssuedToken, ScopeSet};
        use std::time::SystemTime;

        let issuer = "https://canopy.example.com";
        let api_resource = format!("{issuer}/api");

        let config = OAuthConfig::builder(issuer)
            .resource_scopes(&api_resource, ["api:read", "api:write"])
            .build();

        let mut server = MockOAuthServer::new();
        let resource_clone = api_resource.clone();

        server.expect_introspect().returning(move |token| {
            if token != "read-only-token" {
                return Ok(None);
            }

            let subject =
                CanopyOAuthSubject::new(Uuid::from_u128(1).into(), Uuid::from_u128(2).into());

            let now = SystemTime::now();

            let mut issued = IssuedToken::new(
                token,
                ClientId::new("canopy-cli"),
                Some(subject.to_string()),
                ScopeSet::parse("api:read").unwrap(),
                now + std::time::Duration::from_secs(600),
                now,
            );

            issued.resource = vec![resource_clone.clone()];

            Ok(Some(Arc::new(issued)))
        });

        let mut users = MockUserRepository::new();

        users.expect_get().returning(|_, id| {
            let now = Utc::now();

            Ok(Some(User {
                id,
                display_name: "Alice".into(),
                status: UserStatus::Active,
                role: UserRole::Member,
                revision: 1,
                details: canopy_server_repositories::users::UserDetails::Human(
                    canopy_server_repositories::users::HumanDetails {
                        email: "alice@example.com".into(),
                        email_verified: true,
                    },
                ),
                created_at: now,
            }))
        });

        let mut tenants = MockTenantRepository::new();

        tenants.expect_get().returning(|id| {
            Ok(Some(Tenant {
                id,
                slug: "acme".parse().unwrap(),
                root_plugin_instance: uuid::Uuid::nil().into(),
                auth: AuthConfig::Oidc(TenantOidcConfig {
                    issuer_url: "https://idp.example".into(),
                    client_id: "canopy".into(),
                    client_secret: "secret".into(),
                    redirect_uri: "https://canopy.example/api/auth/callback".into(),
                    max_age_seconds: None,
                }),
            }))
        });

        let users = Arc::new(users);
        let accounts = AccountVerifier::new(users.clone(), Arc::new(tenants));

        let resource_service = Arc::new(OAuthResourceService::new(
            config,
            Arc::new(server),
            accounts.clone(),
        ));

        let bearer_service = Arc::new(BearerAuthService::new(
            resource_service,
            users,
            accounts,
            Arc::new(canopy_services::token::TokenGenerator),
        ));

        let (mut parts, _) = axum::http::Request::builder()
            .method("GET")
            .header(header::AUTHORIZATION, "Bearer invalid")
            .extension(bearer_service.clone())
            .body(())
            .unwrap()
            .into_parts();

        let err = ApiPrincipal::<ApiRead>::from_request_parts(&mut parts, &())
            .await
            .err()
            .unwrap()
            .into_response();

        assert_eq!(err.status(), StatusCode::UNAUTHORIZED);

        let challenge = err.headers()[header::WWW_AUTHENTICATE].to_str().unwrap();

        assert!(challenge.contains("error=\"invalid_token\""), "{challenge}");

        assert!(
            challenge.contains(
                "resource_metadata=\"https://canopy.example.com/.well-known/oauth-protected-resource/api\""
            ),
            "{challenge}"
        );

        assert!(challenge.contains("scope=\"api:read\""), "{challenge}");

        let (mut parts, _) = axum::http::Request::builder()
            .method("POST")
            .header(header::AUTHORIZATION, "Bearer read-only-token")
            .extension(bearer_service.clone())
            .body(())
            .unwrap()
            .into_parts();

        let err = ApiPrincipal::<ApiWrite>::from_request_parts(&mut parts, &())
            .await
            .err()
            .unwrap()
            .into_response();

        assert_eq!(err.status(), StatusCode::FORBIDDEN);

        let challenge = err.headers()[header::WWW_AUTHENTICATE].to_str().unwrap();

        assert!(
            challenge.contains("error=\"insufficient_scope\""),
            "{challenge}"
        );

        assert!(challenge.contains("scope=\"api:write\""), "{challenge}");

        let (mut parts, _) = axum::http::Request::builder()
            .method("GET")
            .header(header::AUTHORIZATION, "Bearer read-only-token")
            .extension(bearer_service)
            .body(())
            .unwrap()
            .into_parts();

        let err = ApiPrincipal::<ApiAdminRead>::from_request_parts(&mut parts, &())
            .await
            .err()
            .unwrap()
            .into_response();

        assert_eq!(err.status(), StatusCode::FORBIDDEN);

        let challenge = err.headers()[header::WWW_AUTHENTICATE].to_str().unwrap();

        assert!(
            challenge.contains("error=\"insufficient_scope\""),
            "{challenge}"
        );

        assert!(
            challenge.contains("scope=\"api:admin:read\""),
            "{challenge}"
        );
    }

    #[tokio::test]
    async fn scoped_tenant_session_verifies_matching_tenant_and_rejects_mismatch() {
        let token = format!("{}{}", "x".repeat(11), Uuid::from_u128(2).simple());
        let secure_cookie = format!("__Secure-canopy_session={token}");

        let (mut matching_parts, _) = axum::http::Request::builder()
            .header(header::COOKIE, &secure_cookie)
            .extension(verifier())
            .extension(ScopedTenantSlug("acme".into()))
            .body(())
            .unwrap()
            .into_parts();

        assert!(
            AuthenticatedSession::from_request_parts(&mut matching_parts, &())
                .await
                .is_ok()
        );

        let (mut mismatched_parts, _) = axum::http::Request::builder()
            .header(header::COOKIE, &secure_cookie)
            .extension(verifier())
            .extension(ScopedTenantSlug("other".into()))
            .body(())
            .unwrap()
            .into_parts();

        assert!(
            AuthenticatedSession::from_request_parts(&mut mismatched_parts, &())
                .await
                .is_err()
        );
    }
}

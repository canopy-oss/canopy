use std::sync::Arc;

use canopy_server_repositories::{
    oauth::{
        MockOAuthRepository, MockOAuthRepositoryTransaction, OAuthAuthorizationCode, OAuthGrant,
        OAuthGrantId, OAuthRefreshToken, PendingOAuthAuthorization,
    },
    tenant::{AuthConfig, MockTenantRepository, Tenant, TenantId, TenantOidcConfig, TenantSlug},
    users::{MockUserRepository, Profile, User, UserId, UserRole, UserStatus},
};
use chrono::{Duration, Utc};
use openidconnect::{AuthorizationCode, ClientId, RefreshToken, url::Url};
use uuid::Uuid;

use super::*;
use crate::oauth::{
    ClientMetadata, MockClientMetadataResolver,
    tokens::{PkceChallenge, Secret},
};

const CLIENT_ID: &str = "https://client.example.com/oauth/client.json";
const REDIRECT_URI: &str = "http://127.0.0.1:43210/callback";
const REGISTERED_REDIRECT_URI: &str = "http://127.0.0.1/callback";

fn tenant_id() -> TenantId {
    TenantId::from(Uuid::from_u128(1))
}

fn user_id() -> UserId {
    UserId::from(Uuid::from_u128(2))
}

fn sample_tenant() -> Tenant {
    Tenant {
        id: tenant_id(),
        slug: TenantSlug::try_from("acme".to_owned()).unwrap(),
        auth: AuthConfig::Oidc(TenantOidcConfig {
            issuer_url: "https://idp.example.com".into(),
            client_id: "canopy".into(),
            client_secret: "secret".into(),
            redirect_uri: "https://canopy.example.com/api/auth/callback".into(),
            max_age_seconds: None,
        }),
        root_plugin_instance: None,
    }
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

fn pkce_pair() -> (String, String) {
    let verifier = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-._~";
    let challenge = PkceChallenge::from_verifier(verifier).into_string();

    (verifier.to_owned(), challenge)
}

fn build_service(
    oauth_repo: MockOAuthRepository,
    resolver: MockClientMetadataResolver,
) -> OAuthAuthorizationService {
    let mut users = MockUserRepository::new();

    users
        .expect_get()
        .returning(|_, _| Ok(Some(sample_user(UserStatus::Active))));

    let mut tenants = MockTenantRepository::new();

    tenants
        .expect_get()
        .returning(|_| Ok(Some(sample_tenant())));

    let mut config = OAuthConfig::for_origin("https://canopy.example.com");
    config.supported_scopes = vec!["mcp:access".into(), "mcp:read".into()];

    OAuthAuthorizationService::new(
        config,
        Arc::new(oauth_repo),
        Arc::new(users),
        Arc::new(tenants),
        Arc::new(resolver),
    )
}

fn sample_pending(
    id: Uuid,
    binding: &str,
    reviewed_session_id: Option<Uuid>,
) -> PendingOAuthAuthorization {
    let now = Utc::now();

    PendingOAuthAuthorization {
        id,
        client_id: CLIENT_ID.into(),
        client_name: "Test MCP Client".into(),
        redirect_uri: REDIRECT_URI.into(),
        state: Some("client-state-123".into()),
        code_challenge: pkce_pair().1,
        resource: "https://canopy.example.com/mcp".into(),
        scopes: vec!["mcp:access".into(), "mcp:read".into()],
        browser_binding_hash: Secret::from_raw(binding).sha256_hex(),
        reviewed_tenant_id: reviewed_session_id.map(|_| tenant_id()),
        reviewed_user_id: reviewed_session_id.map(|_| user_id()),
        reviewed_session_id,
        created_at: now,
        expires_at: now + Duration::minutes(10),
    }
}

fn sample_grant(id: OAuthGrantId) -> OAuthGrant {
    OAuthGrant {
        id,
        tenant_id: tenant_id(),
        user_id: user_id(),
        client_id: CLIENT_ID.into(),
        client_name: "Test MCP Client".into(),
        resource: "https://canopy.example.com/mcp".into(),
        scopes: vec!["mcp:access".into(), "mcp:read".into()],
        created_at: Utc::now(),
        last_used_at: Some(Utc::now()),
        revoked_at: None,
    }
}

#[tokio::test]
async fn start_consent_and_approve_bind_session_and_include_iss() {
    let txn_id = Uuid::new_v4();
    let session_id = Uuid::new_v4();
    let binding = "browser-binding-secret";
    let pending_unreviewed = sample_pending(txn_id, binding, None);
    let pending_reviewed = sample_pending(txn_id, binding, Some(session_id));

    let mut resolver = MockClientMetadataResolver::new();

    resolver.expect_resolve().returning(|client_id| {
        let metadata = ClientMetadata {
            client_id: CLIENT_ID.into(),
            client_name: "Test MCP Client".into(),
            redirect_uris: vec![REGISTERED_REDIRECT_URI.into()],
            grant_types: Some(vec!["authorization_code".into(), "refresh_token".into()]),
            response_types: Some(vec!["code".into()]),
            token_endpoint_auth_method: Some("none".into()),
        };

        metadata.validate(client_id)?;

        Ok(metadata)
    });

    let mut repo = MockOAuthRepository::new();

    repo.expect_delete_expired_pending_authorizations()
        .returning(|_| Ok(0));

    repo.expect_create_pending_authorization()
        .returning(|pending| Ok(pending));

    repo.expect_get_pending_authorization()
        .times(1)
        .returning(move |_| Ok(Some(pending_unreviewed.clone())));

    repo.expect_bind_pending_authorization_account()
        .times(1)
        .returning(|_, _, _, _| Ok(true));

    let reviewed_for_mismatch = pending_reviewed.clone();

    repo.expect_get_pending_authorization()
        .times(1)
        .returning(move |_| Ok(Some(reviewed_for_mismatch.clone())));

    let reviewed_for_approve = pending_reviewed.clone();

    repo.expect_get_pending_authorization()
        .times(1)
        .returning(move |_| Ok(Some(reviewed_for_approve.clone())));

    repo.expect_delete_pending_authorization()
        .times(1)
        .returning(move |_| Ok(Some(pending_reviewed.clone())));

    repo.expect_delete_expired_unredeemed_codes()
        .returning(|_| Ok(0));

    repo.expect_create_authorization_code()
        .times(1)
        .returning(|code| Ok(code));

    let service = build_service(repo, resolver);
    let (_, challenge) = pkce_pair();

    let started = service
        .start_authorization(AuthorizationRequest {
            response_type: "code".into(),
            client_id: CLIENT_ID.into(),
            redirect_uri: REDIRECT_URI.into(),
            scope: Some("mcp:access mcp:read".into()),
            state: Some("client-state-123".into()),
            code_challenge: challenge,
            code_challenge_method: "S256".into(),
            resource: Some("https://canopy.example.com/mcp".into()),
        })
        .await
        .unwrap();

    assert!(!started.browser_binding.is_empty());

    let consent = service
        .get_consent_details(txn_id, binding, tenant_id(), user_id(), session_id)
        .await
        .unwrap();

    assert_eq!(consent.client_host, "client.example.com");
    assert_eq!(consent.redirect_host, "127.0.0.1:43210");
    assert!(consent.redirect_is_loopback);

    assert!(matches!(
        service
            .approve_authorization(txn_id, binding, tenant_id(), user_id(), Uuid::new_v4())
            .await,
        Err(OAuthError::SessionChanged)
    ));

    let redirect = service
        .approve_authorization(txn_id, binding, tenant_id(), user_id(), session_id)
        .await
        .unwrap();

    let parsed = Url::parse(&redirect.location).unwrap();

    assert_eq!(
        parsed
            .query_pairs()
            .find(|(k, _)| k == "iss")
            .map(|(_, v)| v.into_owned())
            .as_deref(),
        Some("https://canopy.example.com")
    );

    assert!(parsed.query_pairs().any(|(k, _)| k == "code"));
}

#[tokio::test]
async fn exchange_code_accepts_omitted_redirect_uri_and_revokes_on_replay() {
    let (verifier, challenge) = pkce_pair();
    let raw_code = "raw-auth-code";
    let code_hash = Secret::from_raw(raw_code).sha256_hex();
    let now = Utc::now();
    let prior_grant_id = OAuthGrantId::new();

    let fresh_code = OAuthAuthorizationCode {
        code_hash: code_hash.clone(),
        tenant_id: tenant_id(),
        user_id: user_id(),
        client_id: CLIENT_ID.into(),
        client_name: "Test MCP Client".into(),
        redirect_uri: REDIRECT_URI.into(),
        code_challenge: challenge,
        resource: "https://canopy.example.com/mcp".into(),
        scopes: vec!["mcp:access".into()],
        created_at: now,
        expires_at: now + Duration::seconds(60),
        redeemed_at: None,
        grant_id: None,
    };

    let replayed_code = OAuthAuthorizationCode {
        redeemed_at: Some(now),
        grant_id: Some(prior_grant_id),
        ..fresh_code.clone()
    };

    let mut repo = MockOAuthRepository::new();

    let fresh_precheck = fresh_code.clone();

    repo.expect_find_authorization_code()
        .times(1)
        .returning(move |_| Ok(Some(fresh_precheck.clone())));

    repo.expect_begin_transaction().times(1).returning(move || {
        let code = fresh_code.clone();
        let mut tx = MockOAuthRepositoryTransaction::new();

        tx.expect_find_authorization_code()
            .returning(move |_| Ok(Some(code.clone())));
        tx.expect_create_grant().returning(|grant| Ok(grant));
        tx.expect_mark_authorization_code_redeemed()
            .returning(|_, _, _| Ok(true));
        tx.expect_create_access_token().returning(|token| Ok(token));
        tx.expect_create_refresh_token()
            .returning(|token| Ok(token));
        tx.expect_commit().times(1).returning(|| Ok(()));

        Ok(Box::new(tx))
    });

    let replayed_precheck = replayed_code.clone();

    repo.expect_find_authorization_code()
        .times(1)
        .returning(move |_| Ok(Some(replayed_precheck.clone())));

    repo.expect_begin_transaction().times(1).returning(move || {
        let code = replayed_code.clone();
        let mut tx = MockOAuthRepositoryTransaction::new();

        tx.expect_find_authorization_code()
            .returning(move |_| Ok(Some(code.clone())));

        tx.expect_revoke_grant()
            .times(1)
            .withf(move |id, _| *id == prior_grant_id)
            .returning(|_, _| Ok(true));

        tx.expect_commit().times(1).returning(|| Ok(()));

        Ok(Box::new(tx))
    });

    let service = build_service(repo, MockClientMetadataResolver::new());

    let issued = service
        .exchange_authorization_code(CodeTokenRequest {
            code: AuthorizationCode::new(raw_code.into()),
            redirect_uri: None,
            client_id: ClientId::new(CLIENT_ID.into()),
            code_verifier: verifier.clone(),
            resource: Some("https://canopy.example.com/mcp".into()),
        })
        .await
        .unwrap();

    assert_eq!(issued.scopes, vec!["mcp:access"]);

    assert!(matches!(
        service
            .exchange_authorization_code(CodeTokenRequest {
                code: AuthorizationCode::new(raw_code.into()),
                redirect_uri: None,
                client_id: ClientId::new(CLIENT_ID.into()),
                code_verifier: verifier,
                resource: Some("https://canopy.example.com/mcp".into()),
            })
            .await,
        Err(OAuthError::InvalidGrant)
    ));
}

#[tokio::test]
async fn refresh_supports_scope_narrowing_and_revokes_grant_immediately_on_replay() {
    let grant_id = OAuthGrantId::new();
    let grant = sample_grant(grant_id);
    let now = Utc::now();

    let refresh_token = OAuthRefreshToken {
        id: Uuid::new_v4(),
        grant_id,
        token_hash: Secret::from_raw("refresh-1").sha256_hex(),
        created_at: now,
        expires_at: now + Duration::days(30),
        used_at: None,
    };

    let mut repo = MockOAuthRepository::new();

    let token_1 = refresh_token.clone();
    let grant_1 = grant.clone();

    repo.expect_find_refresh_token_by_hash()
        .times(1)
        .returning(move |_| Ok(Some((token_1.clone(), grant_1.clone()))));

    let token_1_tx = refresh_token.clone();
    let grant_1_tx = grant.clone();

    repo.expect_begin_transaction().times(1).returning(move || {
        let token = token_1_tx.clone();
        let grant = grant_1_tx.clone();
        let mut tx = MockOAuthRepositoryTransaction::new();

        tx.expect_find_refresh_token_by_hash()
            .returning(move |_| Ok(Some((token.clone(), grant.clone()))));
        tx.expect_mark_refresh_token_used()
            .returning(|_, _| Ok(true));
        tx.expect_create_refresh_token()
            .returning(|token| Ok(token));
        tx.expect_create_access_token().returning(|token| Ok(token));
        tx.expect_touch_grant_last_used().returning(|_, _| Ok(()));
        tx.expect_commit().times(1).returning(|| Ok(()));

        Ok(Box::new(tx))
    });

    let mut used_token = refresh_token.clone();
    used_token.used_at = Some(now);

    let token_2 = used_token.clone();
    let grant_2 = grant.clone();

    repo.expect_find_refresh_token_by_hash()
        .times(1)
        .returning(move |_| Ok(Some((token_2.clone(), grant_2.clone()))));

    repo.expect_begin_transaction().times(1).returning(move || {
        let token = used_token.clone();
        let grant = grant.clone();
        let mut tx = MockOAuthRepositoryTransaction::new();

        tx.expect_find_refresh_token_by_hash()
            .returning(move |_| Ok(Some((token.clone(), grant.clone()))));

        tx.expect_mark_refresh_token_used()
            .returning(|_, _| Ok(false));

        tx.expect_revoke_grant()
            .times(1)
            .withf(move |id, _| *id == grant_id)
            .returning(|_, _| Ok(true));

        tx.expect_commit().times(1).returning(|| Ok(()));

        Ok(Box::new(tx))
    });

    let service = build_service(repo, MockClientMetadataResolver::new());

    let narrowed = service
        .refresh_access_token(RefreshTokenRequest {
            refresh_token: RefreshToken::new("refresh-1".into()),
            client_id: ClientId::new(CLIENT_ID.into()),
            scope: Some("mcp:read".into()),
            resource: None,
        })
        .await
        .unwrap();

    assert_eq!(narrowed.scopes, vec!["mcp:read"]);

    assert!(matches!(
        service
            .refresh_access_token(RefreshTokenRequest {
                refresh_token: RefreshToken::new("refresh-1".into()),
                client_id: ClientId::new(CLIENT_ID.into()),
                scope: None,
                resource: None,
            })
            .await,
        Err(OAuthError::InvalidGrant)
    ));
}

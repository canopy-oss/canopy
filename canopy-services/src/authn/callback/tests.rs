use std::{
    collections::VecDeque,
    future::{Ready, ready},
    sync::{Arc, Mutex},
};

use canopy_server_repositories::{
    pending_login::MockPendingLoginRepository,
    session::SessionRepositoryError,
    tenant::{MockTenantRepository, Tenant},
    users::{
        MockUserRepository, MockUserRepositoryTransaction, User, UserRepositoryError,
        UserRepositoryTransaction, UserStatus,
    },
};
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use mockall::predicate::eq;
use openidconnect::{HttpRequest, HttpResponse, url::form_urlencoded};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{
    authn::{AuthenticationServiceConfig, MockOidcProviderCache, MockSessionIssuer},
    object_storage::MockObjectStorage,
};

use super::*;

fn tenant_id() -> TenantId {
    Uuid::from_u128(1).into()
}

fn config() -> TenantOidcConfig {
    TenantOidcConfig {
        issuer_url: "https://idp.example".into(),
        client_id: "canopy-client".into(),
        client_secret: "client-secret".into(),
        redirect_uri: "https://app.example/t/acme/api/auth/callback".into(),
        max_age_seconds: None,
    }
}

fn pending() -> PendingLogin {
    let created_at = Utc::now() - chrono::Duration::seconds(1);

    PendingLogin {
        tenant_id: tenant_id(),
        state: "S".repeat(43),
        nonce: "test-nonce".into(),
        pkce_verifier: "V".repeat(43),
        browser_binding_hash: login::hash("B".repeat(43)),
        expected_issuer: config().issuer_url,
        oidc_config_hash: login::config_hash(&config()).unwrap(),
        redirect_uri: config().redirect_uri,
        max_age_seconds: None,
        created_at,
        expires_at: created_at + chrono::Duration::minutes(10),
        return_path: "/".into(),
        oauth_transaction_id: None,
    }
}

fn callback() -> LoginCallback {
    LoginCallback {
        state: "S".repeat(43),
        code: Some("auth-code".into()),
        issuer: Some(config().issuer_url),
        error: None,
        browser_binding: Some("B".repeat(43)),
    }
}

fn claims() -> Value {
    let now = Utc::now().timestamp();

    json!({
        "iss": "https://idp.example",
        "aud": "canopy-client",
        "sub": "provider-subject",
        "iat": now,
        "exp": now + 300,
        "nonce": "test-nonce",
        "auth_time": now - 300,
        "email": "alice@example.com",
        "email_verified": true,
        "name": "Alice"
    })
}

fn provider_metadata_json(
    iss_parameter_supported: bool,
    token_auth_methods: Option<&[&str]>,
) -> Value {
    let mut metadata = json!({
        "issuer": "https://idp.example",
        "authorization_endpoint": "https://idp.example/authorize",
        "token_endpoint": "https://idp.example/token",
        "jwks_uri": "https://idp.example/keys",
        "userinfo_endpoint": "https://idp.example/userinfo",
        "response_types_supported": ["code"],
        "subject_types_supported": ["public"],
        "id_token_signing_alg_values_supported": ["EdDSA"],
        "code_challenge_methods_supported": ["S256"],
        "authorization_response_iss_parameter_supported": iss_parameter_supported
    });

    if let Some(methods) = token_auth_methods {
        metadata["token_endpoint_auth_methods_supported"] = json!(methods);
    }

    metadata
}

fn cached_metadata_with_jwks(iss_parameter_supported: bool, jwks: Value) -> OidcProviderMetadata {
    let metadata: OidcProviderMetadata =
        serde_json::from_value(provider_metadata_json(iss_parameter_supported, None)).unwrap();
    let jwks = serde_json::from_value(jwks).unwrap();

    metadata.set_jwks(jwks)
}

enum TokenEndpointBehavior {
    Success,
    MissingIdToken,
    ServerError,
    TransportError,
}

struct Provider {
    token: String,
    requests: Mutex<Vec<String>>,
    userinfo: Option<Value>,
    token_behavior: TokenEndpointBehavior,
    iss_parameter_supported: bool,
    token_auth_methods: Option<Vec<&'static str>>,
    jwks_responses: Mutex<VecDeque<Value>>,
}

impl Provider {
    fn new(claims: Value) -> Self {
        let mut header = Header::new(Algorithm::EdDSA);
        header.kid = Some("provider-test".into());
        let key =
            EncodingKey::from_ed_pem(include_bytes!("../testdata/provider_private.pem")).unwrap();

        Self {
            token: encode(&header, &claims, &key).unwrap(),
            requests: Mutex::new(Vec::new()),
            userinfo: None,
            token_behavior: TokenEndpointBehavior::Success,
            iss_parameter_supported: true,
            token_auth_methods: None,
            jwks_responses: Mutex::new(VecDeque::new()),
        }
    }

    fn default_jwks() -> Value {
        serde_json::from_str(include_str!("../testdata/provider_jwks.json")).unwrap()
    }
}

impl<'c> AsyncHttpClient<'c> for Provider {
    type Error = std::io::Error;
    type Future = Ready<Result<HttpResponse, Self::Error>>;

    fn call(&'c self, request: HttpRequest) -> Self::Future {
        let uri = request.uri().to_string();
        self.requests.lock().unwrap().push(uri.clone());

        let (status, body) = match uri.as_str() {
            "https://idp.example/.well-known/openid-configuration" => (
                200,
                provider_metadata_json(
                    self.iss_parameter_supported,
                    self.token_auth_methods.as_deref(),
                ),
            ),
            "https://idp.example/keys" => {
                let jwks = self
                    .jwks_responses
                    .lock()
                    .unwrap()
                    .pop_front()
                    .unwrap_or_else(Self::default_jwks);

                (200, jwks)
            }
            "https://idp.example/token" => {
                assert_eq!(request.method(), "POST");

                let form: std::collections::BTreeMap<_, _> =
                    form_urlencoded::parse(request.body()).collect();

                if self
                    .token_auth_methods
                    .as_ref()
                    .is_some_and(|methods| methods == &["client_secret_post"])
                {
                    assert!(request.headers().get("authorization").is_none());
                    assert_eq!(form["client_id"], config().client_id);
                    assert_eq!(form["client_secret"], config().client_secret);
                } else {
                    assert!(
                        request.headers()["authorization"]
                            .to_str()
                            .unwrap()
                            .starts_with("Basic ")
                    );
                }

                assert_eq!(form["grant_type"], "authorization_code");
                assert_eq!(form["code"], "auth-code");
                assert_eq!(form["code_verifier"], "V".repeat(43));
                assert_eq!(form["redirect_uri"], config().redirect_uri);

                match self.token_behavior {
                    TokenEndpointBehavior::Success => (
                        200,
                        json!({"access_token": "upstream-access", "token_type": "Bearer", "id_token": self.token}),
                    ),
                    TokenEndpointBehavior::MissingIdToken => (
                        200,
                        json!({"access_token": "upstream-access", "token_type": "Bearer"}),
                    ),
                    TokenEndpointBehavior::ServerError => (400, json!({"error": "invalid_grant"})),
                    TokenEndpointBehavior::TransportError => {
                        return ready(Err(std::io::Error::other("connection reset")));
                    }
                }
            }
            "https://idp.example/userinfo" => {
                assert_eq!(request.headers()["authorization"], "Bearer upstream-access");

                (200, self.userinfo.clone().unwrap())
            }
            _ => panic!("unexpected provider request: {uri}"),
        };

        ready(Ok(openidconnect::http::Response::builder()
            .status(status)
            .header("content-type", "application/json")
            .body(serde_json::to_vec(&body).unwrap())
            .unwrap()))
    }
}

fn user() -> User {
    let now = Utc::now();

    User {
        id: Uuid::from_u128(2).into(),
        display_name: "Alice".into(),
        status: UserStatus::Active,
        role: canopy_server_repositories::users::UserRole::Member,
        revision: 1,
        details: canopy_server_repositories::users::UserDetails::Human(
            canopy_server_repositories::users::HumanDetails {
                email: "alice@example.com".into(),
                email_verified: true,
            },
        ),
        created_at: now,
    }
}

fn transaction(commit_fails: bool) -> MockUserRepositoryTransaction {
    let mut tx = MockUserRepositoryTransaction::new();
    tx.expect_find_by_identity()
        .with(eq(OIDCInfo {
            issuer: config().issuer_url,
            subject: "provider-subject".into(),
        }))
        .once()
        .return_once(|_| Ok(Some(user())));
    tx.expect_find_by_email()
        .with(eq("alice@example.com".to_owned()))
        .once()
        .return_once(|_| Ok(Some(user())));
    tx.expect_update()
        .with(
            eq(user().id),
            eq(canopy_server_repositories::users::UserPatch {
                display_name: Some("Alice".into()),
                details: Some(canopy_server_repositories::users::UserDetailsPatch::Human(
                    canopy_server_repositories::users::HumanDetails {
                        email: "alice@example.com".into(),
                        email_verified: true,
                    },
                )),
                ..Default::default()
            }),
        )
        .once()
        .return_once(|_, _| Ok(user()));
    tx.expect_commit().once().return_once(move || {
        if commit_fails {
            Err(UserRepositoryError::TransactionConflict)
        } else {
            Ok(())
        }
    });

    tx
}

fn cache_miss_and_insert() -> MockOidcProviderCache {
    let mut cache = MockOidcProviderCache::new();
    cache
        .expect_get()
        .with(eq("https://idp.example"))
        .once()
        .return_once(|_| None);
    cache
        .expect_insert()
        .withf(|issuer, _| issuer == "https://idp.example")
        .once()
        .return_once(|_, _| ());

    cache
}

fn session_issuer_expecting(
    expected_auth_timestamp: Option<i64>,
) -> (MockSessionIssuer, DateTime<Utc>) {
    let expires_at = Utc::now() + chrono::Duration::hours(1);
    let mut issuer = MockSessionIssuer::new();
    issuer
        .expect_issue()
        .withf(move |tenant, uid, idp_issuer, authenticated_at| {
            *tenant == tenant_id()
                && *uid == user().id
                && idp_issuer == "https://idp.example"
                && expected_auth_timestamp.is_none_or(|ts| authenticated_at.timestamp() == ts)
        })
        .once()
        .return_once(move |_, _, _, _| Ok(("issued-session-token".into(), expires_at)));

    (issuer, expires_at)
}

fn build_service(
    pendings: Vec<Option<PendingLogin>>,
    configs: Vec<AuthConfig>,
    tx: Option<MockUserRepositoryTransaction>,
    session_issuer: MockSessionIssuer,
    object_storage: MockObjectStorage,
    provider_cache: MockOidcProviderCache,
) -> AuthenticationService {
    let mut pending = MockPendingLoginRepository::new();
    let count = pendings.len();
    let mut pendings = VecDeque::from(pendings);

    if count > 0 {
        pending
            .expect_consume()
            .with(eq(tenant_id()), eq("S".repeat(43)))
            .times(count)
            .returning(move |_, _| Ok(pendings.pop_front().unwrap()));
    }

    let mut tenants = MockTenantRepository::new();
    let lookup_count = count;
    let mut configs = VecDeque::from(configs);

    if lookup_count > 0 {
        let mut by_slug = VecDeque::with_capacity(lookup_count);

        for _ in 0..lookup_count {
            let auth = configs
                .pop_front()
                .unwrap_or_else(|| AuthConfig::Oidc(config()));

            by_slug.push_back(auth);
        }

        let slug: TenantSlug = "acme".parse().unwrap();

        tenants
            .expect_get_by_slug()
            .with(eq(slug))
            .times(lookup_count)
            .returning(move |_| {
                Ok(Some(Tenant {
                    id: tenant_id(),
                    slug: "acme".parse().unwrap(),
                    auth: by_slug.pop_front().unwrap(),
                    root_plugin_instance: Uuid::nil().into(),
                }))
            });
    }

    let recheck_count = configs.len();

    if recheck_count > 0 {
        tenants
            .expect_get()
            .with(eq(tenant_id()))
            .times(recheck_count)
            .returning(move |id| {
                Ok(Some(Tenant {
                    id,
                    slug: "acme".parse().unwrap(),
                    auth: configs.pop_front().unwrap(),
                    root_plugin_instance: Uuid::nil().into(),
                }))
            });
    }

    let mut users = MockUserRepository::new();

    if let Some(tx) = tx {
        users
            .expect_begin_transaction()
            .with(eq(tenant_id()))
            .once()
            .return_once(|_| Ok(Box::new(tx) as Box<dyn UserRepositoryTransaction>));
    }

    AuthenticationService::new(
        Arc::new(users),
        Arc::new(tenants),
        Arc::new(pending),
        Arc::new(session_issuer),
        Arc::new(object_storage),
        Arc::new(provider_cache),
        Arc::new(crate::authn::MockPasskeyLoginStarter::new()),
        AuthenticationServiceConfig::default(),
    )
}

#[tokio::test]
async fn successful_callback_commits_the_user_and_issues_a_canopy_session_once() {
    let claims = claims();
    let authentication_time = claims["auth_time"].as_i64().unwrap();
    let (sessions, expected_expiry) = session_issuer_expecting(Some(authentication_time));

    let auth = build_service(
        vec![Some(pending()), None],
        vec![
            AuthConfig::Oidc(config()),
            AuthConfig::Oidc(config()),
            AuthConfig::Oidc(config()),
        ],
        Some(transaction(false)),
        sessions,
        MockObjectStorage::new(),
        cache_miss_and_insert(),
    );

    let provider = Provider::new(claims);

    let CallbackOutcome::WebSession(session) = auth
        .callback_tenant_with_http_client("acme", callback(), &provider)
        .await
        .unwrap()
    else {
        panic!("expected web session outcome");
    };

    assert_eq!(session.tenant_slug, "acme");
    assert_eq!(session.token, "issued-session-token");
    assert_eq!(session.expires_at, expected_expiry);
    assert_eq!(session.return_path, "/");
    assert_eq!(session.state, callback().state);
    assert_eq!(provider.requests.lock().unwrap().len(), 3);

    assert!(matches!(
        auth.callback_tenant_with_http_client("acme", callback(), &provider)
            .await,
        Err(AuthenticationServiceError::InvalidLoginTransaction)
    ));
    assert_eq!(provider.requests.lock().unwrap().len(), 3);
}

#[tokio::test]
async fn oauth_callback_resolves_user_without_issuing_a_browser_session() {
    let oauth_txn = Uuid::new_v4();
    let mut oauth_pending = pending();
    oauth_pending.oauth_transaction_id = Some(oauth_txn);
    oauth_pending.return_path = format!("/oauth/consent?txn={oauth_txn}");

    let auth = build_service(
        vec![Some(oauth_pending)],
        vec![AuthConfig::Oidc(config()), AuthConfig::Oidc(config())],
        Some(transaction(false)),
        MockSessionIssuer::new(),
        MockObjectStorage::new(),
        cache_miss_and_insert(),
    );

    let provider = Provider::new(claims());

    let CallbackOutcome::OAuthLogin(oauth_login) = auth
        .callback_tenant_with_http_client("acme", callback(), &provider)
        .await
        .unwrap()
    else {
        panic!("expected OAuth login outcome");
    };

    assert_eq!(oauth_login.tenant_id, tenant_id());
    assert_eq!(oauth_login.tenant_slug, "acme");
    assert_eq!(oauth_login.oauth_transaction_id, oauth_txn);
    assert_eq!(oauth_login.state, callback().state);
}

#[tokio::test]
async fn invalid_tenant_slug_fails_before_repository_access() {
    let auth = build_service(
        vec![],
        vec![],
        None,
        MockSessionIssuer::new(),
        MockObjectStorage::new(),
        MockOidcProviderCache::new(),
    );

    assert!(matches!(
        auth.callback_tenant_with_http_client("invalid slug", callback(), &Provider::new(claims()))
            .await,
        Err(AuthenticationServiceError::InvalidTenantSlug)
    ));
}

#[tokio::test]
async fn invalid_login_secrets_fail_before_consuming_transaction() {
    for (state, browser_binding) in [
        ("short".into(), Some("B".repeat(43))),
        ("S".repeat(43), None),
        ("S".repeat(43), Some("bad secret!".into())),
    ] {
        let mut cb = callback();
        cb.state = state;
        cb.browser_binding = browser_binding;

        let auth = build_service(
            vec![],
            vec![],
            None,
            MockSessionIssuer::new(),
            MockObjectStorage::new(),
            MockOidcProviderCache::new(),
        );

        assert!(matches!(
            auth.callback_tenant_with_http_client("acme", cb, &Provider::new(claims()))
                .await,
            Err(AuthenticationServiceError::InvalidLoginTransaction)
        ));
    }
}

#[tokio::test]
async fn invalid_identity_tokens_never_resolve_a_user_or_issue_a_session() {
    for (name, value) in [
        ("iss", json!("https://attacker.example")),
        ("aud", json!("different-client")),
        ("sub", json!("")),
        ("exp", json!(Utc::now().timestamp() - 1)),
        ("iat", json!(Utc::now().timestamp() + 300)),
        ("nonce", json!("wrong-nonce")),
        ("nonce", Value::Null),
        ("auth_time", json!(Utc::now().timestamp() + 300)),
        ("at_hash", json!("incorrect-hash")),
        ("azp", json!("different-client")),
        ("aud", json!(["canopy-client", "other-client"])),
        ("email", json!("")),
    ] {
        let mut claims = claims();
        claims[name] = value;
        let provider = Provider::new(claims);
        let auth = build_service(
            vec![Some(pending())],
            vec![AuthConfig::Oidc(config())],
            None,
            MockSessionIssuer::new(),
            MockObjectStorage::new(),
            cache_miss_and_insert(),
        );
        let result = auth
            .callback_tenant_with_http_client("acme", callback(), &provider)
            .await;

        assert!(
            matches!(
                result,
                Err(AuthenticationServiceError::InvalidIdentityToken)
            ),
            "{name}"
        );
    }

    let mut missing_id_token_provider = Provider::new(claims());
    missing_id_token_provider.token_behavior = TokenEndpointBehavior::MissingIdToken;

    let auth = build_service(
        vec![Some(pending())],
        vec![AuthConfig::Oidc(config())],
        None,
        MockSessionIssuer::new(),
        MockObjectStorage::new(),
        cache_miss_and_insert(),
    );

    assert!(matches!(
        auth.callback_tenant_with_http_client("acme", callback(), &missing_id_token_provider)
            .await,
        Err(AuthenticationServiceError::InvalidIdentityToken)
    ));
}

#[tokio::test]
async fn wrong_signatures_are_rejected_without_refreshing_fresh_discovery() {
    let mut provider = Provider::new(claims());
    let mut header = Header::new(Algorithm::EdDSA);
    header.kid = Some("unknown-kid".into());
    provider.token = encode(
        &header,
        &claims(),
        &EncodingKey::from_ed_pem(include_bytes!("../testdata/session_private.pem")).unwrap(),
    )
    .unwrap();

    let auth = build_service(
        vec![Some(pending())],
        vec![AuthConfig::Oidc(config())],
        None,
        MockSessionIssuer::new(),
        MockObjectStorage::new(),
        cache_miss_and_insert(),
    );

    assert!(matches!(
        auth.callback_tenant_with_http_client("acme", callback(), &provider)
            .await,
        Err(AuthenticationServiceError::InvalidIdentityToken)
    ));
    assert_eq!(provider.requests.lock().unwrap().len(), 3);
}

#[tokio::test]
async fn mismatched_response_issuer_is_rejected_before_code_exchange() {
    for issuer in [None, Some("https://attacker.example".into())] {
        let missing = issuer.is_none();
        let mut callback = callback();
        callback.issuer = issuer;
        let provider = Provider::new(claims());
        let cache = if missing {
            cache_miss_and_insert()
        } else {
            MockOidcProviderCache::new()
        };
        let auth = build_service(
            vec![Some(pending())],
            vec![AuthConfig::Oidc(config())],
            None,
            MockSessionIssuer::new(),
            MockObjectStorage::new(),
            cache,
        );

        assert!(matches!(
            auth.callback_tenant_with_http_client("acme", callback, &provider)
                .await,
            Err(AuthenticationServiceError::InvalidAuthorizationResponse)
        ));

        let requests = provider.requests.lock().unwrap();

        if missing {
            assert!(!requests.iter().any(|uri| uri.ends_with("/token")));
        } else {
            assert!(requests.is_empty());
        }
    }
}

#[tokio::test]
async fn declined_or_ambiguous_responses_cannot_exchange_codes() {
    for (code, error, expected_denied) in [
        (None, Some("access_denied".into()), true),
        (
            Some("auth-code".into()),
            Some("access_denied".into()),
            false,
        ),
        (None, None, false),
    ] {
        let mut callback = callback();
        callback.code = code;
        callback.error = error;
        let provider = Provider::new(claims());
        let auth = build_service(
            vec![Some(pending())],
            vec![AuthConfig::Oidc(config())],
            None,
            MockSessionIssuer::new(),
            MockObjectStorage::new(),
            MockOidcProviderCache::new(),
        );
        let result = auth
            .callback_tenant_with_http_client("acme", callback, &provider)
            .await;

        if expected_denied {
            assert!(matches!(
                result,
                Err(AuthenticationServiceError::AuthorizationDenied)
            ));
        } else {
            assert!(matches!(
                result,
                Err(AuthenticationServiceError::InvalidAuthorizationResponse)
            ));
        }

        assert!(provider.requests.lock().unwrap().is_empty());
    }
}

#[tokio::test]
async fn configuration_changes_and_disablement_cannot_issue_sessions() {
    for auth_config in [
        AuthConfig::Disabled,
        AuthConfig::Oidc(TenantOidcConfig {
            client_id: "changed".into(),
            ..config()
        }),
    ] {
        let provider = Provider::new(claims());
        let auth = build_service(
            vec![Some(pending())],
            vec![auth_config],
            None,
            MockSessionIssuer::new(),
            MockObjectStorage::new(),
            MockOidcProviderCache::new(),
        );

        assert!(
            auth.callback_tenant_with_http_client("acme", callback(), &provider)
                .await
                .is_err()
        );
        assert!(provider.requests.lock().unwrap().is_empty());
    }

    let auth = build_service(
        vec![Some(pending())],
        vec![AuthConfig::Oidc(config()), AuthConfig::Disabled],
        Some(transaction(false)),
        MockSessionIssuer::new(),
        MockObjectStorage::new(),
        cache_miss_and_insert(),
    );

    assert!(matches!(
        auth.callback_tenant_with_http_client("acme", callback(), &Provider::new(claims()))
            .await,
        Err(AuthenticationServiceError::TenantDisabled)
    ));
}

#[tokio::test]
async fn user_commit_failure_prevents_session_issuance() {
    let auth = build_service(
        vec![Some(pending())],
        vec![AuthConfig::Oidc(config())],
        Some(transaction(true)),
        MockSessionIssuer::new(),
        MockObjectStorage::new(),
        cache_miss_and_insert(),
    );

    assert!(matches!(
        auth.callback_tenant_with_http_client("acme", callback(), &Provider::new(claims()))
            .await,
        Err(AuthenticationServiceError::Repository(
            UserRepositoryError::TransactionConflict
        ))
    ));
}

#[tokio::test]
async fn session_issuance_failure_propagates() {
    let mut sessions = MockSessionIssuer::new();
    sessions.expect_issue().once().return_once(|_, _, _, _| {
        Err(AuthenticationServiceError::SessionRepository(
            SessionRepositoryError::Storage(anyhow::anyhow!("session store down")),
        ))
    });

    let auth = build_service(
        vec![Some(pending())],
        vec![AuthConfig::Oidc(config()), AuthConfig::Oidc(config())],
        Some(transaction(false)),
        sessions,
        MockObjectStorage::new(),
        cache_miss_and_insert(),
    );

    assert!(matches!(
        auth.callback_tenant_with_http_client("acme", callback(), &Provider::new(claims()))
            .await,
        Err(AuthenticationServiceError::SessionRepository(_))
    ));
}

#[tokio::test]
async fn userinfo_fallback_enforces_the_verified_subject() {
    for subject in ["provider-subject", "different-subject"] {
        let mut claims = claims();
        claims.as_object_mut().unwrap().remove("email");
        let mut provider = Provider::new(claims);
        provider.userinfo = Some(json!({
            "sub": subject,
            "email": "alice@example.com",
            "email_verified": true,
            "name": "Alice"
        }));

        let success = subject == "provider-subject";
        let configs = if success {
            vec![AuthConfig::Oidc(config()), AuthConfig::Oidc(config())]
        } else {
            vec![AuthConfig::Oidc(config())]
        };
        let sessions = if success {
            session_issuer_expecting(None).0
        } else {
            MockSessionIssuer::new()
        };

        let auth = build_service(
            vec![Some(pending())],
            configs,
            success.then(|| transaction(false)),
            sessions,
            MockObjectStorage::new(),
            cache_miss_and_insert(),
        );
        let result = auth
            .callback_tenant_with_http_client("acme", callback(), &provider)
            .await;

        assert_eq!(result.is_ok(), success);
    }
}

#[tokio::test]
async fn token_endpoint_rejections_and_transport_errors_do_not_provision_users() {
    for (behavior, expect_invalid_response) in [
        (TokenEndpointBehavior::ServerError, true),
        (TokenEndpointBehavior::TransportError, false),
    ] {
        let mut provider = Provider::new(claims());
        provider.token_behavior = behavior;

        let auth = build_service(
            vec![Some(pending())],
            vec![AuthConfig::Oidc(config())],
            None,
            MockSessionIssuer::new(),
            MockObjectStorage::new(),
            cache_miss_and_insert(),
        );
        let result = auth
            .callback_tenant_with_http_client("acme", callback(), &provider)
            .await;

        if expect_invalid_response {
            assert!(matches!(
                result,
                Err(AuthenticationServiceError::InvalidAuthorizationResponse)
            ));
        } else {
            assert!(matches!(
                result,
                Err(AuthenticationServiceError::ProviderTokenRequest)
            ));
        }
    }
}

#[test]
fn transactions_bind_tenant_state_browser_expiry_and_return_path() {
    let now = Utc::now();

    assert!(validate_transaction(tenant_id(), &callback(), &pending(), now).is_ok());

    for mutate in [
        |p: &mut PendingLogin| p.tenant_id = Uuid::from_u128(9).into(),
        |p: &mut PendingLogin| p.state = "X".repeat(43),
        |p: &mut PendingLogin| p.browser_binding_hash = login::hash("wrong-browser"),
        |p: &mut PendingLogin| p.expires_at = Utc::now() - chrono::Duration::seconds(1),
        |p: &mut PendingLogin| p.return_path = "//attacker.example".into(),
    ] {
        let mut stored = pending();
        mutate(&mut stored);

        assert!(matches!(
            validate_transaction(tenant_id(), &callback(), &stored, now),
            Err(AuthenticationServiceError::InvalidLoginTransaction)
        ));
    }
}

#[test]
fn freshness_checks_preserve_sso_and_require_real_authentication_time_when_requested() {
    let now = Utc::now();
    let mut pending = pending();

    assert!(validate_authentication_time(&pending, now - chrono::Duration::days(10), now).is_ok());

    pending.max_age_seconds = Some(300);

    assert!(
        validate_authentication_time(&pending, now - chrono::Duration::seconds(200), now).is_ok()
    );
    assert!(
        validate_authentication_time(&pending, now - chrono::Duration::seconds(400), now).is_err()
    );

    pending.max_age_seconds = Some(0);

    assert!(validate_authentication_time(&pending, now, now).is_ok());
    assert!(
        validate_authentication_time(
            &pending,
            pending.created_at - chrono::Duration::minutes(2),
            now
        )
        .is_err()
    );
    assert!(
        validate_authentication_time(&pending, now + chrono::Duration::minutes(2), now).is_err()
    );
}

#[tokio::test]
async fn missing_response_issuer_is_accepted_when_provider_does_not_advertise_rfc9207() {
    let mut provider = Provider::new(claims());
    provider.iss_parameter_supported = false;

    let mut cb = callback();
    cb.issuer = None;

    let auth = build_service(
        vec![Some(pending())],
        vec![AuthConfig::Oidc(config()), AuthConfig::Oidc(config())],
        Some(transaction(false)),
        session_issuer_expecting(None).0,
        MockObjectStorage::new(),
        cache_miss_and_insert(),
    );

    let CallbackOutcome::WebSession(session) = auth
        .callback_tenant_with_http_client("acme", cb, &provider)
        .await
        .unwrap()
    else {
        panic!("expected web session outcome");
    };

    assert_eq!(session.tenant_slug, "acme");
}

#[tokio::test]
async fn missing_auth_time_is_accepted_without_max_age_and_rejected_with_max_age() {
    let mut claims = claims();
    claims.as_object_mut().unwrap().remove("auth_time");
    let issued_at = claims["iat"].as_i64().unwrap();

    let provider = Provider::new(claims.clone());
    let auth = build_service(
        vec![Some(pending())],
        vec![AuthConfig::Oidc(config()), AuthConfig::Oidc(config())],
        Some(transaction(false)),
        session_issuer_expecting(Some(issued_at)).0,
        MockObjectStorage::new(),
        cache_miss_and_insert(),
    );

    let CallbackOutcome::WebSession(session) = auth
        .callback_tenant_with_http_client("acme", callback(), &provider)
        .await
        .unwrap()
    else {
        panic!("expected web session outcome");
    };

    assert_eq!(session.tenant_slug, "acme");

    let max_age_config = TenantOidcConfig {
        max_age_seconds: Some(300),
        ..config()
    };
    let mut max_age_pending = pending();
    max_age_pending.max_age_seconds = Some(300);
    max_age_pending.oidc_config_hash = login::config_hash(&max_age_config).unwrap();

    let auth = build_service(
        vec![Some(max_age_pending)],
        vec![AuthConfig::Oidc(max_age_config)],
        None,
        MockSessionIssuer::new(),
        MockObjectStorage::new(),
        cache_miss_and_insert(),
    );

    assert!(matches!(
        auth.callback_tenant_with_http_client("acme", callback(), &Provider::new(claims))
            .await,
        Err(AuthenticationServiceError::InvalidIdentityToken)
    ));
}

#[tokio::test]
async fn client_secret_post_authenticates_token_request_in_form_body() {
    let mut provider = Provider::new(claims());
    provider.token_auth_methods = Some(vec!["client_secret_post"]);

    let auth = build_service(
        vec![Some(pending())],
        vec![AuthConfig::Oidc(config()), AuthConfig::Oidc(config())],
        Some(transaction(false)),
        session_issuer_expecting(None).0,
        MockObjectStorage::new(),
        cache_miss_and_insert(),
    );

    let CallbackOutcome::WebSession(session) = auth
        .callback_tenant_with_http_client("acme", callback(), &provider)
        .await
        .unwrap()
    else {
        panic!("expected web session outcome");
    };

    assert_eq!(session.tenant_slug, "acme");
}

#[tokio::test]
async fn callback_uses_cached_provider_without_rediscovery() {
    let cached = cached_metadata_with_jwks(true, Provider::default_jwks());
    let mut cache = MockOidcProviderCache::new();
    cache
        .expect_get()
        .with(eq("https://idp.example"))
        .once()
        .return_once(move |_| Some(cached));

    let provider = Provider::new(claims());
    let auth = build_service(
        vec![Some(pending())],
        vec![AuthConfig::Oidc(config()), AuthConfig::Oidc(config())],
        Some(transaction(false)),
        session_issuer_expecting(None).0,
        MockObjectStorage::new(),
        cache,
    );

    auth.callback_tenant_with_http_client("acme", callback(), &provider)
        .await
        .unwrap();

    assert_eq!(
        *provider.requests.lock().unwrap(),
        vec!["https://idp.example/token"]
    );
}

#[tokio::test]
async fn callback_refreshes_cached_jwks_on_unknown_kid() {
    let stale_metadata = cached_metadata_with_jwks(true, json!({"keys": []}));
    let mut cache = MockOidcProviderCache::new();
    cache
        .expect_get()
        .with(eq("https://idp.example"))
        .once()
        .return_once(move |_| Some(stale_metadata));
    cache
        .expect_insert()
        .withf(|issuer, _| issuer == "https://idp.example")
        .once()
        .return_once(|_, _| ());

    let provider = Provider::new(claims());
    let auth = build_service(
        vec![Some(pending())],
        vec![AuthConfig::Oidc(config()), AuthConfig::Oidc(config())],
        Some(transaction(false)),
        session_issuer_expecting(None).0,
        MockObjectStorage::new(),
        cache,
    );

    auth.callback_tenant_with_http_client("acme", callback(), &provider)
        .await
        .unwrap();

    assert_eq!(
        *provider.requests.lock().unwrap(),
        vec![
            "https://idp.example/token",
            "https://idp.example/.well-known/openid-configuration",
            "https://idp.example/keys",
        ]
    );
}

#[tokio::test]
async fn store_profile_image_response_streams_valid_images_and_skips_invalid_responses() {
    let expected_key: crate::object_storage::ObjectKey =
        UserProfileImageKey::new(tenant_id(), user().id).into();
    let captured = Arc::new(Mutex::new(None::<ObjectStream>));
    let writer = captured.clone();

    let mut storage = MockObjectStorage::new();
    storage
        .expect_put()
        .withf(move |key, _| key == &expected_key)
        .once()
        .returning(move |_, stream| {
            *writer.lock().unwrap() = Some(stream);

            Ok(())
        });

    let auth = build_service(
        vec![],
        vec![],
        None,
        MockSessionIssuer::new(),
        storage,
        MockOidcProviderCache::new(),
    );

    let ok_response = reqwest::Response::from(
        openidconnect::http::Response::builder()
            .status(200)
            .header("content-type", "image/png; charset=binary")
            .body(b"png-avatar-bytes".to_vec())
            .unwrap(),
    );

    auth.store_profile_image_response(tenant_id(), user().id, ok_response)
        .await;

    let stream = captured.lock().unwrap().take().unwrap();

    assert_eq!(stream.content_type, "image/png");
    assert_eq!(
        stream.collect_bytes().await.unwrap().as_ref(),
        b"png-avatar-bytes"
    );

    let mut failing_storage = MockObjectStorage::new();
    failing_storage
        .expect_put()
        .once()
        .return_once(|_, _| Err(ObjectStorageError::Storage(anyhow::anyhow!("disk full"))));

    let failing_auth = build_service(
        vec![],
        vec![],
        None,
        MockSessionIssuer::new(),
        failing_storage,
        MockOidcProviderCache::new(),
    );

    let valid_response = reqwest::Response::from(
        openidconnect::http::Response::builder()
            .status(200)
            .header("content-type", "image/png")
            .body(b"png-avatar-bytes".to_vec())
            .unwrap(),
    );

    failing_auth
        .store_profile_image_response(tenant_id(), user().id, valid_response)
        .await;

    let strict_auth = build_service(
        vec![],
        vec![],
        None,
        MockSessionIssuer::new(),
        MockObjectStorage::new(),
        MockOidcProviderCache::new(),
    );

    for invalid_response in [
        openidconnect::http::Response::builder()
            .status(404)
            .header("content-type", "image/png")
            .body(b"missing".to_vec())
            .unwrap(),
        openidconnect::http::Response::builder()
            .status(200)
            .header("content-type", "text/html")
            .body(b"<html/>".to_vec())
            .unwrap(),
        openidconnect::http::Response::builder()
            .status(200)
            .header("content-type", "image/png")
            .header("content-length", "0")
            .body(Vec::new())
            .unwrap(),
    ] {
        strict_auth
            .store_profile_image_response(
                tenant_id(),
                user().id,
                reqwest::Response::from(invalid_response),
            )
            .await;
    }
}

#[tokio::test]
async fn callback_continues_when_profile_image_url_is_invalid_or_disallowed() {
    for picture in ["not a valid url", "http://cdn.example/avatar.png"] {
        let mut claims = claims();
        claims["picture"] = json!(picture);

        let auth = build_service(
            vec![Some(pending())],
            vec![AuthConfig::Oidc(config()), AuthConfig::Oidc(config())],
            Some(transaction(false)),
            session_issuer_expecting(None).0,
            MockObjectStorage::new(),
            cache_miss_and_insert(),
        );

        auth.callback_tenant_with_http_client("acme", callback(), &Provider::new(claims))
            .await
            .unwrap();
    }
}

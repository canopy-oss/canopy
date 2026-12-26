use std::{
    collections::{BTreeMap, VecDeque},
    future::{Ready, ready},
    sync::{Arc, Mutex},
};

use canopy_server_repositories::{
    pending_login::{MockPendingLoginRepository, PendingLoginRepositoryError},
    tenant::{MockTenantRepository, Tenant, TenantId, TenantRepositoryError},
    users::MockUserRepository,
};
use mockall::predicate::eq;
use openidconnect::{HttpResponse, PkceCodeVerifier};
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
        issuer_url: "https://idp.example/tenant".into(),
        client_id: "canopy-client".into(),
        client_secret: "client-secret".into(),
        redirect_uri: "https://app.example/t/acme/api/auth/callback".into(),
        max_age_seconds: None,
    }
}

fn metadata() -> Value {
    json!({
        "issuer": "https://idp.example/tenant",
        "authorization_endpoint": "https://idp.example/authorize",
        "token_endpoint": "https://idp.example/token",
        "jwks_uri": "https://idp.example/keys",
        "response_types_supported": ["code"],
        "subject_types_supported": ["public"],
        "id_token_signing_alg_values_supported": ["EdDSA"],
        "code_challenge_methods_supported": ["S256"],
        "authorization_response_iss_parameter_supported": true
    })
}

fn parsed_metadata(value: Value) -> OidcProviderMetadata {
    serde_json::from_value(value).unwrap()
}

struct Provider {
    responses: Mutex<VecDeque<(String, HttpResponse)>>,
}

impl Provider {
    fn new(metadata: Value) -> Self {
        Self {
            responses: Mutex::new(VecDeque::from([
                (
                    "https://idp.example/tenant/.well-known/openid-configuration".into(),
                    Self::response(200, metadata),
                ),
                (
                    "https://idp.example/keys".into(),
                    Self::response(200, json!({"keys": []})),
                ),
            ])),
        }
    }

    fn empty() -> Self {
        Self {
            responses: Mutex::new(VecDeque::new()),
        }
    }

    fn response(status: u16, body: Value) -> HttpResponse {
        openidconnect::http::Response::builder()
            .status(status)
            .header("content-type", "application/json")
            .body(serde_json::to_vec(&body).unwrap())
            .unwrap()
    }
}

impl<'c> AsyncHttpClient<'c> for Provider {
    type Error = std::io::Error;
    type Future = Ready<Result<HttpResponse, Self::Error>>;

    fn call(&'c self, request: HttpRequest) -> Self::Future {
        let (url, response) = self.responses.lock().unwrap().pop_front().unwrap();
        assert_eq!(request.uri().to_string(), url);
        assert_eq!(request.method(), "GET");
        assert!(request.headers().get("authorization").is_none());

        ready(Ok(response))
    }
}

fn service_with_mocks(
    tenants: MockTenantRepository,
    pending: MockPendingLoginRepository,
    provider_cache: MockOidcProviderCache,
) -> AuthenticationService {
    AuthenticationService::new(
        Arc::new(MockUserRepository::new()),
        Arc::new(tenants),
        Arc::new(pending),
        Arc::new(MockSessionIssuer::new()),
        Arc::new(MockObjectStorage::new()),
        Arc::new(provider_cache),
        Arc::new(crate::authn::MockPasskeyLoginStarter::new()),
        AuthenticationServiceConfig::default(),
    )
}

fn service(
    auth: Option<AuthConfig>,
    pending: MockPendingLoginRepository,
    provider_cache: MockOidcProviderCache,
) -> AuthenticationService {
    let mut tenants = MockTenantRepository::new();
    tenants
        .expect_get_by_slug()
        .with(eq("acme"
            .parse::<canopy_server_repositories::tenant::TenantSlug>()
            .unwrap()))
        .once()
        .return_once(move |_| {
            Ok(auth.map(|auth| Tenant {
                id: tenant_id(),
                slug: "acme".parse().unwrap(),
                auth,
                root_plugin_instance: Uuid::nil().into(),
            }))
        });

    service_with_mocks(tenants, pending, provider_cache)
}

fn cache_miss_without_insert() -> MockOidcProviderCache {
    let mut cache = MockOidcProviderCache::new();
    cache
        .expect_get()
        .with(eq("https://idp.example/tenant"))
        .once()
        .return_once(|_| None);

    cache
}

fn cache_miss_and_insert() -> MockOidcProviderCache {
    let mut cache = MockOidcProviderCache::new();
    cache
        .expect_get()
        .with(eq("https://idp.example/tenant"))
        .once()
        .return_once(|_| None);
    cache
        .expect_insert()
        .withf(|issuer, _| issuer == "https://idp.example/tenant")
        .once()
        .return_once(|_, _| ());

    cache
}

#[tokio::test]
async fn login_persists_bound_transactions_and_uses_cache_across_calls() {
    for max_age_seconds in [None, Some(0), Some(300)] {
        let config = TenantOidcConfig {
            max_age_seconds,
            ..config()
        };
        let stored = Arc::new(Mutex::new(Vec::new()));
        let captured = stored.clone();
        let mut pending = MockPendingLoginRepository::new();
        pending
            .expect_create()
            .withf(|tenant, _| *tenant == tenant_id())
            .times(2)
            .returning(move |_, transaction| {
                captured.lock().unwrap().push(transaction.clone());

                Ok(transaction)
            });

        let mut tenants = MockTenantRepository::new();
        let selected_config = config.clone();
        tenants
            .expect_get_by_slug()
            .with(eq("acme"
                .parse::<canopy_server_repositories::tenant::TenantSlug>()
                .unwrap()))
            .times(2)
            .returning(move |_| {
                Ok(Some(Tenant {
                    id: tenant_id(),
                    slug: "acme".parse().unwrap(),
                    auth: AuthConfig::Oidc(selected_config.clone()),
                    root_plugin_instance: Uuid::nil().into(),
                }))
            });

        let cached_entry = Arc::new(Mutex::new(None::<OidcProviderMetadata>));
        let reader = cached_entry.clone();
        let writer = cached_entry.clone();
        let mut cache = MockOidcProviderCache::new();
        cache
            .expect_get()
            .with(eq("https://idp.example/tenant"))
            .times(2)
            .returning(move |_| reader.lock().unwrap().clone());
        cache
            .expect_insert()
            .withf(|issuer, _| issuer == "https://idp.example/tenant")
            .once()
            .returning(move |_, metadata| {
                *writer.lock().unwrap() = Some(metadata);
            });

        let service = service_with_mocks(tenants, pending, cache);
        let provider = Provider::new(metadata());

        for (index, return_path) in [(0, Some("/workspace")), (1, Some("//attacker.example"))] {
            let before = Utc::now();
            let login = service
                .login_tenant_inner("acme", return_path, None, &provider)
                .await
                .unwrap();
            let stored = stored.lock().unwrap();
            let transaction = stored.last().unwrap();
            let query: BTreeMap<_, _> = login.authorization_url.query_pairs().collect();

            assert_eq!(query["response_type"], "code");
            assert_eq!(query["client_id"], config.client_id);
            assert_eq!(query["redirect_uri"], config.redirect_uri);
            assert_eq!(query["scope"], "openid email profile");
            assert_eq!(query["state"], transaction.state);
            assert_eq!(login.state.secret(), &transaction.state);
            assert_eq!(query["nonce"], transaction.nonce);
            assert_eq!(query["code_challenge_method"], "S256");
            assert!(!query.contains_key("claims"));

            let challenge = PkceCodeChallenge::from_code_verifier_sha256(&PkceCodeVerifier::new(
                transaction.pkce_verifier.clone(),
            ));

            assert_eq!(query["code_challenge"], challenge.as_str());
            assert_eq!(
                query.get("max_age").map(|age| age.to_string()),
                max_age_seconds.map(|age| age.to_string())
            );
            assert_eq!(transaction.expected_issuer, config.issuer_url);
            assert_eq!(transaction.redirect_uri, query["redirect_uri"]);
            assert_eq!(transaction.tenant_id, tenant_id());
            assert_eq!(transaction.oidc_config_hash, config_hash(&config).unwrap());
            assert_eq!(transaction.max_age_seconds, max_age_seconds);
            assert_eq!(
                transaction.return_path,
                if index == 0 { "/workspace" } else { "/" }
            );
            assert!(transaction.created_at >= before);
            assert!(transaction.created_at <= Utc::now());
            assert_eq!(transaction.expires_at, login.expires_at);
            assert_eq!(
                transaction.expires_at - transaction.created_at,
                chrono::Duration::minutes(10)
            );
            assert_eq!(
                transaction.browser_binding_hash,
                hash(login.browser_binding.secret())
            );
            assert_ne!(
                transaction.browser_binding_hash,
                *login.browser_binding.secret()
            );

            for secret in [
                &transaction.pkce_verifier,
                login.browser_binding.secret(),
                &config.client_secret,
            ] {
                assert!(!login.authorization_url.as_str().contains(secret));
            }

            assert_eq!(transaction.state.len(), 43);
            assert_eq!(transaction.nonce.len(), 43);
            assert_eq!(transaction.pkce_verifier.len(), 43);
            assert_eq!(login.browser_binding.secret().len(), 43);
            assert!(provider.responses.lock().unwrap().is_empty());
        }

        let stored = stored.lock().unwrap();
        assert_ne!(stored[0].state, stored[1].state);
        assert_ne!(stored[0].nonce, stored[1].nonce);
        assert_ne!(stored[0].pkce_verifier, stored[1].pkce_verifier);
        assert_ne!(
            stored[0].browser_binding_hash,
            stored[1].browser_binding_hash
        );
    }
}

#[tokio::test]
async fn cache_hit_skips_network_discovery_completely() {
    let mut pending = MockPendingLoginRepository::new();
    pending
        .expect_create()
        .once()
        .returning(|_, transaction| Ok(transaction));

    let cached = parsed_metadata(metadata());
    let mut cache = MockOidcProviderCache::new();
    cache
        .expect_get()
        .with(eq("https://idp.example/tenant"))
        .once()
        .return_once(move |_| Some(cached));

    let result = service(Some(AuthConfig::Oidc(config())), pending, cache)
        .login_tenant_with_http_client("acme", &Provider::empty())
        .await;

    assert!(result.is_ok());
}

#[tokio::test]
async fn unknown_and_disabled_tenants_fail_before_discovery_or_writes() {
    for auth in [None, Some(AuthConfig::Disabled)] {
        let unknown = auth.is_none();
        let result = service(
            auth,
            MockPendingLoginRepository::new(),
            MockOidcProviderCache::new(),
        )
        .login_tenant("acme")
        .await;

        if unknown {
            assert!(matches!(
                result,
                Err(AuthenticationServiceError::TenantNotFound)
            ));
        } else {
            assert!(matches!(
                result,
                Err(AuthenticationServiceError::TenantDisabled)
            ));
        }
    }
}

#[tokio::test]
async fn invalid_slugs_fail_before_repository_access() {
    let auth = service_with_mocks(
        MockTenantRepository::new(),
        MockPendingLoginRepository::new(),
        MockOidcProviderCache::new(),
    );

    assert!(matches!(
        auth.login_tenant("invalid slug").await,
        Err(AuthenticationServiceError::InvalidTenantSlug)
    ));
}

#[test]
fn insecure_development_urls_are_restricted_to_literal_loopback_hosts() {
    for value in [
        "http://localhost:8080",
        "http://127.0.0.1:8080",
        "http://[::1]:8080",
    ] {
        let url = Url::parse(value).unwrap();

        assert!(!is_allowed_oidc_url(&url, false));
        assert!(is_allowed_oidc_url(&url, true));
    }

    for value in [
        "http://example.com",
        "http://localhost.example.com",
        "http://user@localhost",
        "http://localhost#fragment",
    ] {
        assert!(!is_allowed_oidc_url(&Url::parse(value).unwrap(), true));
    }
}

#[tokio::test]
async fn invalid_configuration_fails_before_discovery_or_writes() {
    for (field, value) in [
        ("issuer_url", "not a URL"),
        ("issuer_url", "http://idp.example"),
        ("issuer_url", "https://user:password@idp.example"),
        ("issuer_url", "https://idp.example?query=1"),
        ("issuer_url", "https://idp.example#fragment"),
        ("client_id", " "),
        ("client_secret", ""),
        ("redirect_uri", "/auth/callback"),
        ("redirect_uri", "http://app.example/callback"),
        ("redirect_uri", "https://app.example/callback#fragment"),
        (
            "redirect_uri",
            "https://app.example/callback?tenant_id=00000000-0000-0000-0000-000000000099",
        ),
        (
            "redirect_uri",
            "https://app.example/t/other/api/auth/callback",
        ),
    ] {
        let mut config = serde_json::to_value(config()).unwrap();
        config[field] = json!(value);
        let config = serde_json::from_value(config).unwrap();
        let result = service(
            Some(AuthConfig::Oidc(config)),
            MockPendingLoginRepository::new(),
            MockOidcProviderCache::new(),
        )
        .login_tenant("acme")
        .await;

        assert!(
            matches!(
                result,
                Err(AuthenticationServiceError::InvalidOidcConfiguration)
            ),
            "{field} = {value}"
        );
    }
}

#[tokio::test]
async fn unusable_providers_fail_without_caching_or_persisting_transactions() {
    for (field, value) in [
        ("response_types_supported", json!(["id_token"])),
        ("code_challenge_methods_supported", json!(["plain"])),
        ("code_challenge_methods_supported", json!([])),
        ("grant_types_supported", json!(["implicit"])),
        (
            "token_endpoint_auth_methods_supported",
            json!(["private_key_jwt"]),
        ),
        (
            "authorization_endpoint",
            json!("http://idp.example/authorize"),
        ),
        ("token_endpoint", json!(null)),
        ("token_endpoint", json!("http://idp.example/token")),
        ("userinfo_endpoint", json!("http://idp.example/userinfo")),
    ] {
        let mut metadata = metadata();
        metadata[field] = value;
        let result = service(
            Some(AuthConfig::Oidc(config())),
            MockPendingLoginRepository::new(),
            cache_miss_without_insert(),
        )
        .login_tenant_with_http_client("acme", &Provider::new(metadata))
        .await;

        assert!(
            matches!(result, Err(AuthenticationServiceError::UnsupportedProvider)),
            "{field}"
        );
    }
}

#[test]
fn client_auth_type_prefers_basic_and_supports_post() {
    let default_meta = parsed_metadata(metadata());

    assert!(matches!(
        client_auth_type(&default_meta),
        Some(AuthType::BasicAuth)
    ));

    let mut both = metadata();
    both["token_endpoint_auth_methods_supported"] =
        json!(["client_secret_post", "client_secret_basic"]);

    assert!(matches!(
        client_auth_type(&parsed_metadata(both)),
        Some(AuthType::BasicAuth)
    ));

    let mut post_only = metadata();
    post_only["token_endpoint_auth_methods_supported"] = json!(["client_secret_post"]);

    assert!(matches!(
        client_auth_type(&parsed_metadata(post_only)),
        Some(AuthType::RequestBody)
    ));

    let mut unsupported = metadata();
    unsupported["token_endpoint_auth_methods_supported"] = json!(["private_key_jwt"]);

    assert!(client_auth_type(&parsed_metadata(unsupported)).is_none());
}

#[tokio::test]
async fn providers_without_rfc9207_iss_support_and_with_client_secret_post_are_accepted() {
    let mut without_iss_flag = metadata();
    without_iss_flag
        .as_object_mut()
        .unwrap()
        .remove("authorization_response_iss_parameter_supported");

    let mut iss_false = metadata();
    iss_false["authorization_response_iss_parameter_supported"] = json!(false);

    let mut post_only = metadata();
    post_only["token_endpoint_auth_methods_supported"] = json!(["client_secret_post"]);

    for provider_metadata in [without_iss_flag, iss_false, post_only] {
        let mut pending = MockPendingLoginRepository::new();
        pending
            .expect_create()
            .once()
            .returning(|_, transaction| Ok(transaction));

        let result = service(
            Some(AuthConfig::Oidc(config())),
            pending,
            cache_miss_and_insert(),
        )
        .login_tenant_with_http_client("acme", &Provider::new(provider_metadata))
        .await;

        assert!(result.is_ok());
    }
}

#[tokio::test]
async fn discovery_rejects_issuer_mismatches_and_insecure_jwks_before_fetching_keys() {
    for (field, value) in [
        ("issuer", "https://different.example"),
        ("jwks_uri", "http://idp.example/keys"),
        ("jwks_uri", "https://user:password@idp.example/keys"),
    ] {
        let mut metadata = metadata();
        metadata[field] = json!(value);
        let provider = Provider::new(metadata);
        let result = service(
            Some(AuthConfig::Oidc(config())),
            MockPendingLoginRepository::new(),
            cache_miss_without_insert(),
        )
        .login_tenant_with_http_client("acme", &provider)
        .await;

        assert!(
            matches!(result, Err(AuthenticationServiceError::ProviderDiscovery)),
            "{field}"
        );
        assert_eq!(provider.responses.lock().unwrap().len(), 1);
    }
}

#[tokio::test]
async fn discovery_does_not_follow_redirect_responses() {
    let provider = Provider {
        responses: Mutex::new(VecDeque::from([(
            "https://idp.example/tenant/.well-known/openid-configuration".into(),
            openidconnect::http::Response::builder()
                .status(302)
                .header("location", "https://different.example")
                .body(Vec::new())
                .unwrap(),
        )])),
    };
    let result = service(
        Some(AuthConfig::Oidc(config())),
        MockPendingLoginRepository::new(),
        cache_miss_without_insert(),
    )
    .login_tenant_with_http_client("acme", &provider)
    .await;

    assert!(matches!(
        result,
        Err(AuthenticationServiceError::ProviderDiscovery)
    ));
    assert!(provider.responses.lock().unwrap().is_empty());
}

#[tokio::test]
async fn persistence_failure_never_returns_redirect_instructions() {
    let mut pending = MockPendingLoginRepository::new();
    pending.expect_create().once().return_once(|_, _| {
        Err(PendingLoginRepositoryError::EngineError(
            std::io::Error::other("database unavailable").into(),
        ))
    });

    let result = service(
        Some(AuthConfig::Oidc(config())),
        pending,
        cache_miss_and_insert(),
    )
    .login_tenant_with_http_client("acme", &Provider::new(metadata()))
    .await;

    assert!(matches!(
        result,
        Err(AuthenticationServiceError::PendingLoginRepository(_))
    ));
}

#[tokio::test]
async fn tenant_repository_errors_propagate() {
    let mut tenants = MockTenantRepository::new();
    tenants.expect_get_by_slug().once().return_once(|_| {
        Err(TenantRepositoryError::EngineError(
            std::io::Error::other("database unavailable").into(),
        ))
    });

    let service = service_with_mocks(
        tenants,
        MockPendingLoginRepository::new(),
        MockOidcProviderCache::new(),
    );

    assert!(matches!(
        service.login_tenant("acme").await,
        Err(AuthenticationServiceError::TenantRepository(_))
    ));
}

#[test]
fn configuration_hash_binds_every_selected_setting() {
    let original = config_hash(&config()).unwrap();

    for (field, value) in [
        ("issuer_url", json!("https://other.example")),
        ("client_id", json!("other-client")),
        ("client_secret", json!("rotated-secret")),
        ("redirect_uri", json!("https://app.example/other-callback")),
        ("max_age_seconds", json!(0)),
    ] {
        let mut changed = serde_json::to_value(config()).unwrap();
        changed[field] = value;
        let changed = serde_json::from_value(changed).unwrap();

        assert_ne!(original, config_hash(&changed).unwrap(), "{field}");
    }
}

#[test]
fn tenant_redirect_uri_scopes_default_callback_path_and_validates_tenant_slug() {
    let slug: TenantSlug = "acme".parse().unwrap();

    let scoped = tenant_redirect_uri(
        RedirectUrl::new("https://app.example/api/auth/callback".into()).unwrap(),
        &slug,
    )
    .unwrap();

    assert_eq!(
        scoped.as_str(),
        "https://app.example/t/acme/api/auth/callback"
    );

    let explicit = tenant_redirect_uri(
        RedirectUrl::new("https://app.example/t/acme/api/auth/callback".into()).unwrap(),
        &slug,
    )
    .unwrap();

    assert_eq!(
        explicit.as_str(),
        "https://app.example/t/acme/api/auth/callback"
    );

    let custom = tenant_redirect_uri(
        RedirectUrl::new("https://app.example/auth/custom/callback".into()).unwrap(),
        &slug,
    )
    .unwrap();

    assert_eq!(custom.as_str(), "https://app.example/auth/custom/callback");

    for invalid in [
        "https://app.example/t/beta/api/auth/callback",
        "https://app.example/t/ACME/api/auth/callback",
        "https://app.example/api/auth/callback?tenant_id=1",
    ] {
        let result = tenant_redirect_uri(RedirectUrl::new(invalid.into()).unwrap(), &slug);

        assert!(
            matches!(
                result,
                Err(AuthenticationServiceError::InvalidOidcConfiguration)
            ),
            "{invalid}"
        );
    }
}

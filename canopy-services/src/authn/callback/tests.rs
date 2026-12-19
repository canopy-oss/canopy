use std::{
    collections::VecDeque,
    future::{Ready, ready},
    sync::{Arc, Mutex},
};

use canopy_server_repositories::{
    pending_login::MockPendingLoginRepository,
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

use super::*;

fn tenant_id() -> TenantId {
    Uuid::from_u128(1).into()
}

fn config() -> TenantOidcConfig {
    TenantOidcConfig {
        issuer_url: "https://idp.example".into(),
        client_id: "canopy-client".into(),
        client_secret: "client-secret".into(),
        redirect_uri: "https://app.example/api/auth/callback".into(),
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
        redirect_uri: format!("{}?tenant_id={}", config().redirect_uri, tenant_id()),
        max_age_seconds: None,
        created_at,
        expires_at: created_at + chrono::Duration::minutes(10),
        return_path: "/".into(),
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

    json!({"iss":"https://idp.example","aud":"canopy-client","sub":"provider-subject","iat":now,"exp":now+300,
        "nonce":"test-nonce","auth_time":now-300,"email":"alice@example.com","email_verified":true,"name":"Alice"})
}

struct Provider {
    token: String,
    requests: Mutex<Vec<String>>,
    userinfo: Option<Value>,
    token_error: bool,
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
            token_error: false,
        }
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
                json!({
                    "issuer":"https://idp.example", "authorization_endpoint":"https://idp.example/authorize",
                    "token_endpoint":"https://idp.example/token", "jwks_uri":"https://idp.example/keys", "userinfo_endpoint":"https://idp.example/userinfo",
                    "response_types_supported":["code"],"subject_types_supported":["public"],"id_token_signing_alg_values_supported":["EdDSA"],
                    "code_challenge_methods_supported":["S256"],"authorization_response_iss_parameter_supported":true
                }),
            ),
            "https://idp.example/keys" => (
                200,
                serde_json::from_str(include_str!("../testdata/provider_jwks.json")).unwrap(),
            ),
            "https://idp.example/token" => {
                assert_eq!(request.method(), "POST");
                assert!(
                    request.headers()["authorization"]
                        .to_str()
                        .unwrap()
                        .starts_with("Basic ")
                );
                let form: std::collections::BTreeMap<_, _> =
                    form_urlencoded::parse(request.body()).collect();
                assert_eq!(form["grant_type"], "authorization_code");
                assert_eq!(form["code"], "auth-code");
                assert_eq!(form["code_verifier"], "V".repeat(43));
                assert_eq!(
                    form["redirect_uri"],
                    format!("{}?tenant_id={}", config().redirect_uri, tenant_id())
                );

                if self.token_error {
                    (400, json!({"error":"invalid_grant"}))
                } else {
                    (
                        200,
                        json!({"access_token":"upstream-access","token_type":"Bearer","id_token":self.token}),
                    )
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
                avatar_url: None,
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
                        avatar_url: None,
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

fn service(
    pendings: Vec<Option<PendingLogin>>,
    configs: Vec<AuthConfig>,
    tx: Option<MockUserRepositoryTransaction>,
) -> AuthenticationService {
    let mut pending = MockPendingLoginRepository::new();
    let count = pendings.len();
    let mut pendings = VecDeque::from(pendings);
    pending
        .expect_consume()
        .with(eq(tenant_id()), eq("S".repeat(43)))
        .times(count)
        .returning(move |_, _| Ok(pendings.pop_front().unwrap()));
    let mut tenants = MockTenantRepository::new();
    let count = configs.len();
    let mut configs = VecDeque::from(configs);
    tenants
        .expect_get()
        .with(eq(tenant_id()))
        .times(count)
        .returning(move |id| {
            Ok(Some(Tenant {
                id,
                slug: "acme".parse().unwrap(),
                auth: configs.pop_front().unwrap(),
                root_plugin_instance: None,
            }))
        });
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
        crate::authn::test_support::session_tokens(),
    )
}

#[tokio::test]
async fn successful_callback_commits_the_user_and_issues_a_canopy_session_once() {
    let auth = service(
        vec![Some(pending()), None],
        vec![AuthConfig::Oidc(config()), AuthConfig::Oidc(config())],
        Some(transaction(false)),
    );

    let claims = claims();
    let authentication_time = claims["auth_time"].as_i64().unwrap();
    let provider = Provider::new(claims);

    let session = auth
        .callback_tenant_with_http_client(tenant_id(), callback(), &provider)
        .await
        .unwrap();

    let verified = auth.session_tokens.verify(&session.token).await.unwrap();

    assert_eq!(verified.user_id, user().id);
    assert_eq!(verified.tenant_id, tenant_id());
    assert_eq!(verified.identity_provider_issuer, "https://idp.example");
    assert_eq!(verified.authenticated_at.timestamp(), authentication_time);
    assert_eq!(session.return_path, "/");
    assert_eq!(session.state, callback().state);
    assert_eq!(provider.requests.lock().unwrap().len(), 3);

    assert!(matches!(
        auth.callback_tenant_with_http_client(tenant_id(), callback(), &provider)
            .await,
        Err(AuthenticationServiceError::InvalidLoginTransaction)
    ));
    assert_eq!(provider.requests.lock().unwrap().len(), 3);
}

#[tokio::test]
async fn invalid_identity_tokens_never_resolve_a_user_or_issue_a_session() {
    for (name, value) in [
        ("iss", json!("https://attacker.example")),
        ("aud", json!("different-client")),
        ("exp", json!(Utc::now().timestamp() - 1)),
        ("iat", json!(Utc::now().timestamp() + 300)),
        ("nonce", json!("wrong-nonce")),
        ("nonce", Value::Null),
        ("auth_time", Value::Null),
        ("auth_time", json!(Utc::now().timestamp() + 300)),
        ("at_hash", json!("incorrect-hash")),
        ("azp", json!("different-client")),
        ("aud", json!(["canopy-client", "other-client"])),
        ("email", json!("")),
    ] {
        let mut claims = claims();
        claims[name] = value;
        let provider = Provider::new(claims);
        let auth = service(
            vec![Some(pending())],
            vec![AuthConfig::Oidc(config())],
            None,
        );
        let result = auth
            .callback_tenant_with_http_client(tenant_id(), callback(), &provider)
            .await;

        assert!(
            matches!(
                result,
                Err(AuthenticationServiceError::InvalidIdentityToken)
            ),
            "{name}"
        );
    }
}

#[tokio::test]
async fn wrong_signatures_are_rejected_by_the_oidc_crate() {
    let mut provider = Provider::new(claims());
    let mut header = Header::new(Algorithm::EdDSA);
    header.kid = Some("provider-test".into());
    provider.token = encode(
        &header,
        &claims(),
        &EncodingKey::from_ed_pem(include_bytes!("../testdata/session_private.pem")).unwrap(),
    )
    .unwrap();
    let auth = service(
        vec![Some(pending())],
        vec![AuthConfig::Oidc(config())],
        None,
    );

    assert!(matches!(
        auth.callback_tenant_with_http_client(tenant_id(), callback(), &provider)
            .await,
        Err(AuthenticationServiceError::InvalidIdentityToken)
    ));
}

#[tokio::test]
async fn mismatched_response_issuer_is_rejected_before_code_exchange() {
    for issuer in [None, Some("https://attacker.example".into())] {
        let mut callback = callback();
        callback.issuer = issuer;
        let provider = Provider::new(claims());
        let auth = service(
            vec![Some(pending())],
            vec![AuthConfig::Oidc(config())],
            None,
        );

        assert!(matches!(
            auth.callback_tenant_with_http_client(tenant_id(), callback, &provider)
                .await,
            Err(AuthenticationServiceError::InvalidAuthorizationResponse)
        ));
        assert!(provider.requests.lock().unwrap().is_empty());
    }
}

#[tokio::test]
async fn declined_or_ambiguous_responses_cannot_exchange_codes() {
    for code in [None, Some("auth-code".into())] {
        let ambiguous = code.is_some();
        let mut callback = callback();
        callback.code = code;
        callback.error = Some("access_denied".into());
        let provider = Provider::new(claims());
        let auth = service(
            vec![Some(pending())],
            vec![AuthConfig::Oidc(config())],
            None,
        );
        let result = auth
            .callback_tenant_with_http_client(tenant_id(), callback, &provider)
            .await;

        if ambiguous {
            assert!(matches!(
                result,
                Err(AuthenticationServiceError::InvalidAuthorizationResponse)
            ));
        } else {
            assert!(matches!(
                result,
                Err(AuthenticationServiceError::AuthorizationDenied)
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
        let auth = service(vec![Some(pending())], vec![auth_config], None);

        assert!(
            auth.callback_tenant_with_http_client(tenant_id(), callback(), &provider)
                .await
                .is_err()
        );
        assert!(provider.requests.lock().unwrap().is_empty());
    }

    let auth = service(
        vec![Some(pending())],
        vec![AuthConfig::Oidc(config()), AuthConfig::Disabled],
        Some(transaction(false)),
    );

    assert!(matches!(
        auth.callback_tenant_with_http_client(tenant_id(), callback(), &Provider::new(claims()))
            .await,
        Err(AuthenticationServiceError::TenantDisabled)
    ));
}

#[tokio::test]
async fn user_commit_failure_prevents_session_issuance() {
    let auth = service(
        vec![Some(pending())],
        vec![AuthConfig::Oidc(config())],
        Some(transaction(true)),
    );

    assert!(matches!(
        auth.callback_tenant_with_http_client(tenant_id(), callback(), &Provider::new(claims()))
            .await,
        Err(AuthenticationServiceError::Repository(
            UserRepositoryError::TransactionConflict
        ))
    ));
}

#[tokio::test]
async fn userinfo_fallback_enforces_the_verified_subject() {
    for subject in ["provider-subject", "different-subject"] {
        let mut claims = claims();
        claims.as_object_mut().unwrap().remove("email");
        let mut provider = Provider::new(claims);
        provider.userinfo = Some(
            json!({"sub":subject,"email":"alice@example.com","email_verified":true,"name":"Alice"}),
        );
        let success = subject == "provider-subject";
        let configs = if success {
            vec![AuthConfig::Oidc(config()), AuthConfig::Oidc(config())]
        } else {
            vec![AuthConfig::Oidc(config())]
        };
        let auth = service(
            vec![Some(pending())],
            configs,
            success.then(|| transaction(false)),
        );
        let result = auth
            .callback_tenant_with_http_client(tenant_id(), callback(), &provider)
            .await;

        assert_eq!(result.is_ok(), success);
    }
}

#[tokio::test]
async fn token_endpoint_rejections_do_not_provision_users() {
    let mut provider = Provider::new(claims());
    provider.token_error = true;
    let auth = service(
        vec![Some(pending())],
        vec![AuthConfig::Oidc(config())],
        None,
    );

    assert!(matches!(
        auth.callback_tenant_with_http_client(tenant_id(), callback(), &provider)
            .await,
        Err(AuthenticationServiceError::InvalidAuthorizationResponse)
    ));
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

//! Embedded Ed25519 OIDC identity provider for hermetic E2E authentication tests.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use aws_lc_rs::signature::{Ed25519KeyPair, KeyPair};
use axum::{
    Form, Json, Router,
    extract::{Query, State},
    http::{HeaderMap, StatusCode},
    response::{Html, IntoResponse, Redirect, Response},
    routing::{get, post},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::Utc;
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;
use url::Url;
use uuid::Uuid;

pub const CLIENT_ID: &str = "canopy-e2e-web";
pub const CLIENT_SECRET: &str = "canopy-e2e-client-secret";
const KEY_ID: &str = "e2e-ed25519-key";

/// Persona identity issued by the embedded OIDC identity provider.
#[derive(Debug, Clone)]
pub struct OidcPersona {
    pub slug: String,
    pub sub: String,
    pub display_name: String,
    pub email: String,
    pub picture_url: Option<String>,
}

impl OidcPersona {
    pub fn defaults() -> Vec<Self> {
        vec![
            Self {
                slug: "alice".into(),
                sub: "oidc-sub-alice".into(),
                display_name: "Alice Developer".into(),
                email: "alice@example.test".into(),
                picture_url: None,
            },
            Self {
                slug: "bob".into(),
                sub: "oidc-sub-bob".into(),
                display_name: "Bob Builder".into(),
                email: "bob@example.test".into(),
                picture_url: None,
            },
            Self {
                slug: "charlie".into(),
                sub: "oidc-sub-charlie".into(),
                display_name: "Charlie Designer".into(),
                email: "charlie@example.test".into(),
                picture_url: None,
            },
            Self {
                slug: "diana".into(),
                sub: "oidc-sub-diana".into(),
                display_name: "Diana QA".into(),
                email: "diana@example.test".into(),
                picture_url: None,
            },
        ]
    }
}

#[derive(Debug, Clone)]
struct PendingAuthCode {
    persona: OidcPersona,
    client_id: String,
    redirect_uri: String,
    nonce: Option<String>,
    code_challenge: Option<String>,
}

struct IdpState {
    issuer: String,
    encoding_key: EncodingKey,
    jwks: Value,
    personas: HashMap<String, OidcPersona>,
    interactive: Mutex<bool>,
    default_persona: Mutex<String>,
    codes: Mutex<HashMap<String, PendingAuthCode>>,
    access_tokens: Mutex<HashMap<String, OidcPersona>>,
}

/// Running local OIDC identity provider bound to an ephemeral loopback TCP port.
pub struct EmbeddedOidcIdp {
    issuer: String,
    state: Arc<IdpState>,
    shutdown: CancellationToken,
}

impl EmbeddedOidcIdp {
    /// Starts an embedded OIDC provider on an ephemeral loopback port.
    pub async fn start(interactive: bool) -> anyhow::Result<Self> {
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&aws_lc_rs::rand::SystemRandom::new())
            .map_err(|_| anyhow::anyhow!("generate Ed25519 keypair"))?;

        let key_pair = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref())
            .map_err(|_| anyhow::anyhow!("parse Ed25519 PKCS#8 key"))?;

        let public_x = URL_SAFE_NO_PAD.encode(key_pair.public_key().as_ref());
        let encoding_key = EncodingKey::from_ed_der(pkcs8.as_ref());

        let jwks = json!({
            "keys": [{
                "kty": "OKP",
                "kid": KEY_ID,
                "use": "sig",
                "alg": "EdDSA",
                "crv": "Ed25519",
                "x": public_x,
            }]
        });

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let issuer = format!("http://localhost:{}", addr.port());

        let personas: HashMap<String, OidcPersona> = OidcPersona::defaults()
            .into_iter()
            .map(|p| (p.slug.clone(), p))
            .collect();

        let state = Arc::new(IdpState {
            issuer: issuer.clone(),
            encoding_key,
            jwks,
            personas,
            interactive: Mutex::new(interactive),
            default_persona: Mutex::new("alice".into()),
            codes: Mutex::new(HashMap::new()),
            access_tokens: Mutex::new(HashMap::new()),
        });

        let router = Router::new()
            .route("/.well-known/openid-configuration", get(discovery))
            .route("/keys", get(jwks_handler))
            .route("/authorize", get(authorize_get).post(authorize_post))
            .route("/token", post(token_handler))
            .route("/userinfo", get(userinfo_handler))
            .route("/avatar/{slug}", get(avatar_handler))
            .with_state(Arc::clone(&state));

        let shutdown = CancellationToken::new();
        let shutdown_signal = shutdown.clone();

        tokio::spawn(async move {
            let _ = axum::serve(listener, router)
                .with_graceful_shutdown(async move {
                    shutdown_signal.cancelled().await;
                })
                .await;
        });

        Ok(Self {
            issuer,
            state,
            shutdown,
        })
    }

    pub fn issuer_url(&self) -> &str {
        &self.issuer
    }

    /// Selects which persona non-interactive `/authorize` calls issue tokens for.
    pub fn set_default_persona(&self, slug: &str) {
        *self.state.default_persona.lock().unwrap() = slug.to_owned();
    }

    /// Toggles interactive HTML persona chooser vs immediate redirect on `/authorize`.
    pub fn set_interactive(&self, interactive: bool) {
        *self.state.interactive.lock().unwrap() = interactive;
    }
}

impl Drop for EmbeddedOidcIdp {
    fn drop(&mut self) {
        self.shutdown.cancel();
    }
}

async fn discovery(State(state): State<Arc<IdpState>>) -> Json<Value> {
    Json(json!({
        "issuer": state.issuer,
        "authorization_endpoint": format!("{}/authorize", state.issuer),
        "token_endpoint": format!("{}/token", state.issuer),
        "jwks_uri": format!("{}/keys", state.issuer),
        "userinfo_endpoint": format!("{}/userinfo", state.issuer),
        "response_types_supported": ["code"],
        "subject_types_supported": ["public"],
        "id_token_signing_alg_values_supported": ["EdDSA"],
        "token_endpoint_auth_methods_supported": ["client_secret_basic", "client_secret_post"],
        "code_challenge_methods_supported": ["S256"],
        "authorization_response_iss_parameter_supported": true,
    }))
}

async fn jwks_handler(State(state): State<Arc<IdpState>>) -> Json<Value> {
    Json(state.jwks.clone())
}

#[derive(Debug, Deserialize)]
struct AuthorizeQuery {
    client_id: String,
    redirect_uri: String,
    state: String,
    nonce: Option<String>,
    code_challenge: Option<String>,
    persona: Option<String>,
}

async fn authorize_get(
    State(state): State<Arc<IdpState>>,
    Query(query): Query<AuthorizeQuery>,
) -> Response {
    let interactive = *state.interactive.lock().unwrap();

    if !interactive || query.persona.is_some() {
        let slug = query
            .persona
            .unwrap_or_else(|| state.default_persona.lock().unwrap().clone());

        return issue_code_redirect(
            &state,
            &slug,
            query.client_id,
            query.redirect_uri,
            query.state,
            query.nonce,
            query.code_challenge,
        );
    }

    let html = render_login_page(&query);

    Html(html).into_response()
}

#[derive(Debug, Deserialize)]
struct AuthorizeForm {
    persona: String,
    client_id: String,
    redirect_uri: String,
    state: String,
    nonce: Option<String>,
    code_challenge: Option<String>,
}

async fn authorize_post(
    State(state): State<Arc<IdpState>>,
    Form(form): Form<AuthorizeForm>,
) -> Response {
    let nonce = form.nonce.filter(|v| !v.is_empty());
    let code_challenge = form.code_challenge.filter(|v| !v.is_empty());

    issue_code_redirect(
        &state,
        &form.persona,
        form.client_id,
        form.redirect_uri,
        form.state,
        nonce,
        code_challenge,
    )
}

fn issue_code_redirect(
    state: &IdpState,
    persona_slug: &str,
    client_id: String,
    redirect_uri: String,
    oauth_state: String,
    nonce: Option<String>,
    code_challenge: Option<String>,
) -> Response {
    let Some(mut persona) = state.personas.get(persona_slug).cloned() else {
        return (
            StatusCode::BAD_REQUEST,
            format!("unknown persona `{persona_slug}`"),
        )
            .into_response();
    };

    if persona.picture_url.is_none() {
        persona.picture_url = Some(format!("{}/avatar/{}", state.issuer, persona.slug));
    }

    let code = format!("code_{}", Uuid::new_v4().simple());

    state.codes.lock().unwrap().insert(
        code.clone(),
        PendingAuthCode {
            persona,
            client_id,
            redirect_uri: redirect_uri.clone(),
            nonce,
            code_challenge,
        },
    );

    let Ok(mut url) = Url::parse(&redirect_uri) else {
        return (StatusCode::BAD_REQUEST, "invalid redirect_uri").into_response();
    };

    url.query_pairs_mut()
        .append_pair("code", &code)
        .append_pair("state", &oauth_state)
        .append_pair("iss", &state.issuer);

    Redirect::to(url.as_str()).into_response()
}

fn render_login_page(query: &AuthorizeQuery) -> String {
    let escape = |s: &str| {
        s.replace('&', "&amp;")
            .replace('"', "&quot;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    };

    let client_id = escape(&query.client_id);
    let redirect_uri = escape(&query.redirect_uri);
    let state = escape(&query.state);
    let nonce = escape(query.nonce.as_deref().unwrap_or(""));
    let challenge = escape(query.code_challenge.as_deref().unwrap_or(""));

    format!(
        r#"<!doctype html>
<html lang="en">
<head><meta charset="utf-8"><title>Canopy E2E IdP</title></head>
<body>
  <h1>Canopy E2E Sign In</h1>
  <form method="post" action="/authorize">
    <input type="hidden" name="client_id" value="{client_id}">
    <input type="hidden" name="redirect_uri" value="{redirect_uri}">
    <input type="hidden" name="state" value="{state}">
    <input type="hidden" name="nonce" value="{nonce}">
    <input type="hidden" name="code_challenge" value="{challenge}">
    <button type="submit" name="persona" value="alice">Sign in as Alice Developer</button>
    <button type="submit" name="persona" value="bob">Sign in as Bob Builder</button>
    <button type="submit" name="persona" value="charlie">Sign in as Charlie Designer</button>
    <button type="submit" name="persona" value="diana">Sign in as Diana QA</button>
  </form>
</body>
</html>"#
    )
}

#[derive(Debug, Deserialize)]
struct TokenRequest {
    grant_type: String,
    code: String,
    redirect_uri: Option<String>,
    code_verifier: Option<String>,
    client_id: Option<String>,
    client_secret: Option<String>,
}

#[derive(Debug, Serialize)]
struct TokenResponse {
    access_token: String,
    token_type: &'static str,
    expires_in: u64,
    id_token: String,
}

async fn token_handler(
    State(state): State<Arc<IdpState>>,
    headers: HeaderMap,
    Form(form): Form<TokenRequest>,
) -> Response {
    if form.grant_type != "authorization_code" {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "unsupported_grant_type" })),
        )
            .into_response();
    }

    let Some(pending) = state.codes.lock().unwrap().remove(&form.code) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "invalid_grant" })),
        )
            .into_response();
    };

    if let Some(expected_redirect) = form.redirect_uri.as_deref()
        && expected_redirect != pending.redirect_uri
    {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "invalid_grant" })),
        )
            .into_response();
    }

    if !verify_client_auth(&headers, &form, &pending.client_id) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "invalid_client" })),
        )
            .into_response();
    }

    if let Some(challenge) = pending.code_challenge.as_deref() {
        let Some(verifier) = form.code_verifier.as_deref() else {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": "invalid_grant" })),
            )
                .into_response();
        };

        let digest = Sha256::digest(verifier.as_bytes());
        let computed = URL_SAFE_NO_PAD.encode(digest);

        if computed != challenge {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": "invalid_grant" })),
            )
                .into_response();
        }
    }

    let now = Utc::now().timestamp();

    let mut claims = json!({
        "iss": state.issuer,
        "aud": pending.client_id,
        "sub": pending.persona.sub,
        "iat": now,
        "exp": now + 600,
        "auth_time": now,
        "email": pending.persona.email,
        "email_verified": true,
        "name": pending.persona.display_name,
    });

    if let Some(nonce) = pending.nonce {
        claims["nonce"] = Value::String(nonce);
    }

    if let Some(picture) = &pending.persona.picture_url {
        claims["picture"] = Value::String(picture.clone());
    }

    let mut header = Header::new(Algorithm::EdDSA);
    header.kid = Some(KEY_ID.to_owned());

    let Ok(id_token) = encode(&header, &claims, &state.encoding_key) else {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": "server_error" })),
        )
            .into_response();
    };

    let access_token = format!("idp_at_{}", Uuid::new_v4().simple());

    state
        .access_tokens
        .lock()
        .unwrap()
        .insert(access_token.clone(), pending.persona);

    Json(TokenResponse {
        access_token,
        token_type: "Bearer",
        expires_in: 600,
        id_token,
    })
    .into_response()
}

fn verify_client_auth(headers: &HeaderMap, form: &TokenRequest, expected_id: &str) -> bool {
    if let Some(auth) = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Basic "))
        && let Ok(decoded) = base64::engine::general_purpose::STANDARD.decode(auth.trim())
        && let Ok(text) = String::from_utf8(decoded)
        && let Some((id, secret)) = text.split_once(':')
    {
        return id == expected_id && secret == CLIENT_SECRET;
    }

    form.client_id.as_deref() == Some(expected_id)
        && form.client_secret.as_deref() == Some(CLIENT_SECRET)
}

async fn userinfo_handler(State(state): State<Arc<IdpState>>, headers: HeaderMap) -> Response {
    let Some(token) = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
    else {
        return StatusCode::UNAUTHORIZED.into_response();
    };

    let Some(persona) = state.access_tokens.lock().unwrap().get(token).cloned() else {
        return StatusCode::UNAUTHORIZED.into_response();
    };

    Json(json!({
        "sub": persona.sub,
        "name": persona.display_name,
        "email": persona.email,
        "email_verified": true,
        "picture": persona.picture_url,
    }))
    .into_response()
}

/// 1x1 transparent PNG bytes for testing user profile photo sync and serving.
const TINY_PNG: &[u8] = &[
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f, 0x15, 0xc4,
    0x89, 0x00, 0x00, 0x00, 0x0a, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0x00, 0x01, 0x00, 0x00,
    0x05, 0x00, 0x01, 0x0d, 0x0a, 0x2d, 0xb4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae,
    0x42, 0x60, 0x82,
];

async fn avatar_handler() -> impl IntoResponse {
    ([(axum::http::header::CONTENT_TYPE, "image/png")], TINY_PNG)
}

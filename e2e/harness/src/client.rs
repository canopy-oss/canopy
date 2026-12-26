//! HTTP, CookieJar, WebSocket, SSE, OAuth 2.1, and MCP client helpers for E2E tests.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};

use anyhow::{Context, Result, bail};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use canopy_api_client::{AuthHeaderProvider, AuthHook, Client as ApiClient};
use canopy_protocol::{
    LiveClientMessage, LiveObjectId, LiveServerMessage, PluginInstanceId,
    events::{ClientMessage as EventClientMessage, Event, ServerMessage as EventServerMessage},
    live::{decode_frame as decode_live_frame, encode_frame as encode_live_frame},
};
use futures::{SinkExt, StreamExt};
use reqwest::{
    Method, Response, StatusCode,
    header::{
        AUTHORIZATION, COOKIE, HeaderMap, HeaderName, HeaderValue, LOCATION, ORIGIN, SET_COOKIE,
    },
    redirect::Policy,
};
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::net::TcpStream;
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream,
    tungstenite::{Message as WsMessage, client::IntoClientRequest},
};
use url::Url;
use uuid::Uuid;

#[derive(Debug, Clone)]
struct StoredCookie {
    name: String,
    value: String,
    path: String,
}

/// Path-aware cookie jar for driving browser-equivalent session and OAuth flows.
#[derive(Debug, Default, Clone)]
pub struct SimpleCookieJar {
    cookies: Arc<Mutex<Vec<StoredCookie>>>,
}

impl SimpleCookieJar {
    pub fn store_from_headers(&self, headers: &HeaderMap) {
        let mut guard = self.cookies.lock().unwrap();

        for raw in headers.get_all(SET_COOKIE) {
            let Ok(text) = raw.to_str() else {
                continue;
            };

            let mut parts = text.split(';').map(str::trim);
            let Some(pair) = parts.next() else {
                continue;
            };

            let Some((name, value)) = pair.split_once('=') else {
                continue;
            };

            let mut path = "/".to_owned();
            let mut expired = false;

            for attr in parts {
                let lower = attr.to_ascii_lowercase();

                if let Some(p) = lower.strip_prefix("path=") {
                    let original_len = attr.len() - p.len();
                    path = attr[original_len..].to_owned();
                } else if lower == "max-age=0" || lower.starts_with("max-age=-") {
                    expired = true;
                }
            }

            guard.retain(|c| !(c.name == name && c.path == path));

            if !expired && !value.is_empty() {
                guard.push(StoredCookie {
                    name: name.to_owned(),
                    value: value.to_owned(),
                    path,
                });
            }
        }
    }

    pub fn header_for_path(&self, req_path: &str) -> Option<String> {
        let guard = self.cookies.lock().unwrap();

        let matched: Vec<String> = guard
            .iter()
            .filter(|c| path_matches(req_path, &c.path))
            .map(|c| format!("{}={}", c.name, c.value))
            .collect();

        (!matched.is_empty()).then(|| matched.join("; "))
    }

    pub fn get(&self, name: &str) -> Option<String> {
        self.cookies
            .lock()
            .unwrap()
            .iter()
            .find(|c| c.name == name)
            .map(|c| c.value.clone())
    }
}

fn path_matches(req_path: &str, cookie_path: &str) -> bool {
    if cookie_path == "/" {
        return true;
    }

    if req_path == cookie_path {
        return true;
    }

    if cookie_path.ends_with('/') {
        return req_path.starts_with(cookie_path);
    }

    req_path
        .strip_prefix(cookie_path)
        .is_some_and(|rest| rest.starts_with('/'))
}

/// Authenticated (or anonymous) HTTP test client with explicit cookie and origin handling.
#[derive(Clone)]
pub struct TestHttpClient {
    http: reqwest::Client,
    base_url: String,
    origin: String,
    pub cookies: SimpleCookieJar,
    bearer: Option<String>,
    tenant_slug: Option<String>,
}

impl TestHttpClient {
    pub fn new(base_url: impl Into<String>, origin: impl Into<String>) -> Self {
        let http = reqwest::Client::builder()
            .redirect(Policy::none())
            .timeout(Duration::from_secs(30))
            .build()
            .expect("build reqwest client");

        Self {
            http,
            base_url: base_url.into().trim_end_matches('/').to_owned(),
            origin: origin.into().trim_end_matches('/').to_owned(),
            cookies: SimpleCookieJar::default(),
            bearer: None,
            tenant_slug: None,
        }
    }

    pub fn with_base_url(&self, base_url: impl Into<String>) -> Self {
        let mut cloned = self.clone();
        cloned.base_url = base_url.into().trim_end_matches('/').to_owned();
        cloned
    }

    pub fn with_bearer(&self, token: impl Into<String>) -> Self {
        let mut cloned = self.clone();
        cloned.bearer = Some(token.into());
        cloned.tenant_slug = None;
        cloned
    }

    pub fn with_tenant_scope(&self, tenant_slug: impl Into<String>) -> Self {
        let mut cloned = self.clone();
        cloned.tenant_slug = Some(tenant_slug.into());
        cloned
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub fn origin(&self) -> &str {
        &self.origin
    }

    /// Resolves `/api/...` paths with `/t/{tenant}` prefix when operating in session mode.
    pub fn resolve_path(&self, path: &str) -> String {
        if let Some(slug) = &self.tenant_slug
            && !path.starts_with("/t/")
            && (path.starts_with("/api/")
                || path.starts_with("/plugins/")
                || path.starts_with("/api"))
        {
            return format!("/t/{slug}{path}");
        }

        path.to_owned()
    }

    pub fn full_url(&self, path_or_url: &str) -> String {
        if path_or_url.starts_with("http://") || path_or_url.starts_with("https://") {
            return path_or_url.to_owned();
        }

        let resolved = self.resolve_path(path_or_url);

        format!("{}{}", self.base_url, resolved)
    }

    pub async fn send_raw(
        &self,
        method: Method,
        path_or_url: &str,
        extra_headers: HeaderMap,
        body: Option<Vec<u8>>,
        content_type: Option<&str>,
    ) -> Result<Response> {
        let url = self.full_url(path_or_url);
        let parsed = Url::parse(&url).with_context(|| format!("parse url {url}"))?;
        let mut req = self.http.request(method.clone(), &url);

        if let Some(cookie_header) = self.cookies.header_for_path(parsed.path()) {
            req = req.header(COOKIE, cookie_header);
        }

        if let Some(token) = &self.bearer
            && !extra_headers.contains_key(AUTHORIZATION)
        {
            req = req.header(AUTHORIZATION, format!("Bearer {token}"));
        }

        if matches!(
            method,
            Method::POST | Method::PUT | Method::PATCH | Method::DELETE
        ) && !extra_headers.contains_key(ORIGIN)
        {
            req = req.header(ORIGIN, &self.origin);
        }

        if let Some(ct) = content_type {
            req = req.header(reqwest::header::CONTENT_TYPE, ct);
        }

        for (name, value) in &extra_headers {
            req = req.header(name, value);
        }

        if let Some(bytes) = body {
            req = req.body(bytes);
        }

        let resp = req
            .send()
            .await
            .with_context(|| format!("{method} {url}"))?;
        self.cookies.store_from_headers(resp.headers());

        Ok(resp)
    }

    pub async fn get(&self, path: &str) -> Result<Response> {
        self.send_raw(Method::GET, path, HeaderMap::new(), None, None)
            .await
    }

    pub async fn post_empty(&self, path: &str) -> Result<Response> {
        self.send_raw(Method::POST, path, HeaderMap::new(), None, None)
            .await
    }

    pub async fn post_json<T: Serialize + ?Sized>(&self, path: &str, body: &T) -> Result<Response> {
        let bytes = serde_json::to_vec(body)?;

        self.send_raw(
            Method::POST,
            path,
            HeaderMap::new(),
            Some(bytes),
            Some("application/json"),
        )
        .await
    }

    pub async fn put_json<T: Serialize + ?Sized>(&self, path: &str, body: &T) -> Result<Response> {
        let bytes = serde_json::to_vec(body)?;

        self.send_raw(
            Method::PUT,
            path,
            HeaderMap::new(),
            Some(bytes),
            Some("application/json"),
        )
        .await
    }

    pub async fn patch_json<T: Serialize + ?Sized>(
        &self,
        path: &str,
        body: &T,
    ) -> Result<Response> {
        let bytes = serde_json::to_vec(body)?;

        self.send_raw(
            Method::PATCH,
            path,
            HeaderMap::new(),
            Some(bytes),
            Some("application/json"),
        )
        .await
    }

    pub async fn delete(&self, path: &str) -> Result<Response> {
        self.send_raw(Method::DELETE, path, HeaderMap::new(), None, None)
            .await
    }

    /// Invokes a plugin RPC function with an automatic or explicit `Idempotency-Key`.
    pub async fn invoke_rpc(
        &self,
        instance_id: Uuid,
        function: &str,
        data: Value,
        idempotency_key: Option<&str>,
    ) -> Result<Response> {
        let key = idempotency_key
            .map(str::to_owned)
            .unwrap_or_else(|| format!("e2e-{}", Uuid::new_v4().simple()));

        let mut headers = HeaderMap::new();
        headers.insert(
            HeaderName::from_static("idempotency-key"),
            HeaderValue::from_str(&key)?,
        );

        let body = serde_json::to_vec(&json!({
            "function": function,
            "data": data,
        }))?;

        self.send_raw(
            Method::POST,
            &format!("/api/rpc/{instance_id}"),
            headers,
            Some(body),
            Some("application/json"),
        )
        .await
    }

    /// Completes a real OIDC login against the embedded IdP and returns a tenant-scoped session client.
    pub async fn login_oidc(&self, tenant_slug: &str, persona: &str) -> Result<Self> {
        let client = TestHttpClient::new(&self.base_url, &self.origin);

        let login_resp = client
            .post_empty(&format!("/api/auth/login?tenant_slug={tenant_slug}"))
            .await?;

        if login_resp.status() != StatusCode::OK {
            let status = login_resp.status();
            let text = login_resp.text().await.unwrap_or_default();
            bail!("POST /api/auth/login failed ({status}): {text}");
        }

        let login_json: Value = login_resp.json().await?;
        let auth_url = login_json["authorization_url"]
            .as_str()
            .context("missing authorization_url")?;

        let mut idp_url = Url::parse(auth_url)?;
        idp_url.query_pairs_mut().append_pair("persona", persona);

        let idp_resp = client.get(idp_url.as_str()).await?;

        if !idp_resp.status().is_redirection() {
            let status = idp_resp.status();
            let text = idp_resp.text().await.unwrap_or_default();
            bail!("OIDC IdP /authorize did not redirect ({status}): {text}");
        }

        let callback_location = idp_resp
            .headers()
            .get(LOCATION)
            .and_then(|v| v.to_str().ok())
            .context("missing Location from IdP")?
            .to_owned();

        let cb_resp = client.get(&callback_location).await?;

        if !cb_resp.status().is_redirection() {
            let status = cb_resp.status();
            let text = cb_resp.text().await.unwrap_or_default();
            bail!("GET /api/auth/callback failed ({status}): {text}");
        }

        Ok(client.with_tenant_scope(tenant_slug))
    }

    /// Completes a real OAuth 2.1 Authorization Code + PKCE flow (with consent approval) and returns the token JSON.
    pub async fn oauth_pkce_flow(
        &self,
        tenant_slug: &str,
        persona: &str,
        client_id: &str,
        redirect_uri: &str,
        scope: &str,
        resource: &str,
    ) -> Result<Value> {
        let browser = TestHttpClient::new(&self.base_url, &self.origin);
        let verifier = format!(
            "e2e_verifier_{}_{}",
            Uuid::new_v4().simple(),
            Uuid::new_v4().simple()
        );
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        let state = format!("st_{}", Uuid::new_v4().simple());

        let mut authz_url = Url::parse(&format!("{}/authorize", self.base_url))?;
        authz_url
            .query_pairs_mut()
            .append_pair("response_type", "code")
            .append_pair("client_id", client_id)
            .append_pair("redirect_uri", redirect_uri)
            .append_pair("scope", scope)
            .append_pair("resource", resource)
            .append_pair("state", &state)
            .append_pair("code_challenge", &challenge)
            .append_pair("code_challenge_method", "S256")
            .append_pair("tenant", tenant_slug);

        let authorize_resp = browser.get(authz_url.as_str()).await?;

        if !authorize_resp.status().is_redirection() {
            let status = authorize_resp.status();
            let text = authorize_resp.text().await.unwrap_or_default();
            bail!("GET /authorize failed ({status}): {text}");
        }

        let idp_location = authorize_resp
            .headers()
            .get(LOCATION)
            .and_then(|v| v.to_str().ok())
            .context("missing Location from /authorize")?
            .to_owned();

        let mut idp_url = Url::parse(&idp_location)?;
        idp_url.query_pairs_mut().append_pair("persona", persona);

        let idp_resp = browser.get(idp_url.as_str()).await?;
        let cb_location = idp_resp
            .headers()
            .get(LOCATION)
            .and_then(|v| v.to_str().ok())
            .context("missing callback Location from IdP")?
            .to_owned();

        let cb_resp = browser.get(&cb_location).await?;
        let next_location = cb_resp
            .headers()
            .get(LOCATION)
            .and_then(|v| v.to_str().ok())
            .context("missing post-callback Location")?
            .to_owned();

        let final_redirect = if next_location.starts_with("/oauth/consent?") {
            let consent_url = Url::parse(&format!("{}{}", self.base_url, next_location))?;
            let txn = consent_url
                .query_pairs()
                .find_map(|(k, v)| (k == "txn").then(|| v.into_owned()))
                .context("missing txn in consent redirect")?;

            let consent_get = browser
                .get(&format!("/api/oauth/consent?txn={txn}"))
                .await?;

            if consent_get.status() != StatusCode::OK {
                bail!(
                    "GET /api/oauth/consent failed ({}): {}",
                    consent_get.status(),
                    consent_get.text().await.unwrap_or_default()
                );
            }

            let decision_resp = browser
                .post_json(
                    "/api/oauth/consent/decision",
                    &json!({ "txn": txn, "approved": true }),
                )
                .await?;

            if decision_resp.status() != StatusCode::OK {
                bail!(
                    "POST /api/oauth/consent/decision failed ({}): {}",
                    decision_resp.status(),
                    decision_resp.text().await.unwrap_or_default()
                );
            }

            let decision_json: Value = decision_resp.json().await?;

            decision_json["redirect_url"]
                .as_str()
                .context("missing redirect_url in consent decision")?
                .to_owned()
        } else {
            next_location
        };

        let parsed_redirect = Url::parse(&final_redirect)?;
        let code = parsed_redirect
            .query_pairs()
            .find_map(|(k, v)| (k == "code").then(|| v.into_owned()))
            .with_context(|| format!("missing code in redirect {final_redirect}"))?;

        let token_resp = self
            .http
            .post(format!("{}/token", self.base_url))
            .form(&[
                ("grant_type", "authorization_code"),
                ("code", code.as_str()),
                ("redirect_uri", redirect_uri),
                ("client_id", client_id),
                ("code_verifier", verifier.as_str()),
                ("resource", resource),
            ])
            .send()
            .await?;

        if token_resp.status() != StatusCode::OK {
            let status = token_resp.status();
            let text = token_resp.text().await.unwrap_or_default();
            bail!("POST /token failed ({status}): {text}");
        }

        Ok(token_resp.json().await?)
    }

    /// Builds a typed `canopy_api_client::Client` authenticated with this client's Bearer token.
    pub fn typed_api_client(&self) -> Result<ApiClient> {
        let token = self
            .bearer
            .clone()
            .context("typed_api_client requires a bearer token")?;

        let provider = Arc::new(StaticBearer(token));
        let hook = AuthHook::new(provider);

        Ok(ApiClient::new(&self.base_url, hook)?)
    }

    /// Connects to the `/api/events` JSON WebSocket endpoint.
    pub async fn connect_events_ws(&self) -> Result<EventsWsClient> {
        let path = self.resolve_path("/api/events");
        let ws_url = self.ws_url(&path)?;
        let mut request = ws_url.into_client_request()?;

        self.attach_ws_auth_headers(&mut request, &path)?;

        let (stream, _) = tokio_tungstenite::connect_async(request)
            .await
            .context("connect /api/events WebSocket")?;

        Ok(EventsWsClient { stream })
    }

    /// Connects to the `/api/live/{id}/ws` binary CBOR WebSocket endpoint.
    pub async fn connect_live_ws(&self, object_id: LiveObjectId) -> Result<LiveWsClient> {
        let path = self.resolve_path(&format!("/api/live/{object_id}/ws"));
        let ws_url = self.ws_url(&path)?;
        let mut request = ws_url.into_client_request()?;

        self.attach_ws_auth_headers(&mut request, &path)?;

        let (stream, _) = tokio_tungstenite::connect_async(request)
            .await
            .context("connect /api/live/{id}/ws WebSocket")?;

        Ok(LiveWsClient { stream })
    }

    fn ws_url(&self, path: &str) -> Result<String> {
        let http_url = format!("{}{}", self.base_url, path);

        let ws = if let Some(rest) = http_url.strip_prefix("http://") {
            format!("ws://{rest}")
        } else if let Some(rest) = http_url.strip_prefix("https://") {
            format!("wss://{rest}")
        } else {
            bail!("unsupported base url scheme: {http_url}");
        };

        Ok(ws)
    }

    fn attach_ws_auth_headers(
        &self,
        request: &mut tokio_tungstenite::tungstenite::http::Request<()>,
        path: &str,
    ) -> Result<()> {
        if let Some(token) = &self.bearer {
            request
                .headers_mut()
                .insert("Authorization", format!("Bearer {token}").parse()?);
        }

        if let Some(cookie) = self.cookies.header_for_path(path) {
            request.headers_mut().insert("Cookie", cookie.parse()?);
            request.headers_mut().insert("Origin", self.origin.parse()?);
        }

        Ok(())
    }

    /// Calls a Streamable HTTP JSON-RPC method on `/mcp` and returns `(status, session_id, parsed_json)`.
    pub async fn mcp_rpc(
        &self,
        method: &str,
        params: Value,
        session_id: Option<&str>,
    ) -> Result<(StatusCode, Option<String>, Value)> {
        let mut headers = HeaderMap::new();
        headers.insert(
            reqwest::header::ACCEPT,
            HeaderValue::from_static("application/json, text/event-stream"),
        );

        if let Some(sid) = session_id {
            headers.insert(
                HeaderName::from_static("mcp-session-id"),
                HeaderValue::from_str(sid)?,
            );
        }

        let payload = json!({
            "jsonrpc": "2.0",
            "id": Uuid::new_v4().to_string(),
            "method": method,
            "params": params,
        });

        let resp = self
            .send_raw(
                Method::POST,
                "/mcp",
                headers,
                Some(serde_json::to_vec(&payload)?),
                Some("application/json"),
            )
            .await?;

        let status = resp.status();
        let next_sid = resp
            .headers()
            .get("mcp-session-id")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let body = resp.text().await.unwrap_or_default();
        let parsed = parse_json_or_sse_data(&body);

        Ok((status, next_sid, parsed))
    }
}

fn parse_json_or_sse_data(body: &str) -> Value {
    if let Ok(value) = serde_json::from_str::<Value>(body) {
        return value;
    }

    for line in body.lines() {
        if let Some(data) = line.strip_prefix("data:")
            && let Ok(value) = serde_json::from_str::<Value>(data.trim())
        {
            return value;
        }
    }

    json!({ "raw": body })
}

struct StaticBearer(String);

#[async_trait::async_trait]
impl AuthHeaderProvider for StaticBearer {
    async fn authorization_header(&self) -> Result<Option<String>, String> {
        Ok(Some(format!("Bearer {}", self.0)))
    }
}

/// Connected client for `/api/events` JSON WebSocket frames.
pub struct EventsWsClient {
    stream: WebSocketStream<MaybeTlsStream<TcpStream>>,
}

impl EventsWsClient {
    pub async fn subscribe(&mut self, instance_id: PluginInstanceId) -> Result<()> {
        let msg = EventClientMessage::Subscribe { instance_id };
        self.stream
            .send(WsMessage::Text(serde_json::to_string(&msg)?.into()))
            .await?;

        let ack = self.recv_message(Duration::from_secs(5)).await?;

        if ack != (EventServerMessage::Subscribed { instance_id }) {
            bail!("expected Subscribed ack, got {ack:?}");
        }

        Ok(())
    }

    pub async fn unsubscribe(&mut self, instance_id: PluginInstanceId) -> Result<()> {
        let msg = EventClientMessage::Unsubscribe { instance_id };
        self.stream
            .send(WsMessage::Text(serde_json::to_string(&msg)?.into()))
            .await?;

        let ack = self.recv_message(Duration::from_secs(5)).await?;

        if ack != (EventServerMessage::Unsubscribed { instance_id }) {
            bail!("expected Unsubscribed ack, got {ack:?}");
        }

        Ok(())
    }

    pub async fn recv_message(&mut self, wait: Duration) -> Result<EventServerMessage> {
        tokio::time::timeout(wait, async {
            loop {
                match self.stream.next().await {
                    Some(Ok(WsMessage::Text(text))) => {
                        return Ok(serde_json::from_str::<EventServerMessage>(&text)?);
                    }
                    Some(Ok(WsMessage::Ping(payload))) => {
                        let _ = self.stream.send(WsMessage::Pong(payload)).await;
                    }
                    Some(Ok(WsMessage::Close(_))) | None => {
                        bail!("events websocket closed");
                    }
                    Some(Err(err)) => return Err(err.into()),
                    _ => {}
                }
            }
        })
        .await
        .context("timed out waiting for event websocket message")?
    }

    pub async fn recv_event(&mut self, wait: Duration) -> Result<Event> {
        let deadline = tokio::time::Instant::now() + wait;

        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());

            if remaining.is_zero() {
                bail!("timed out waiting for event");
            }

            if let EventServerMessage::Event(event) = self.recv_message(remaining).await? {
                return Ok(event);
            }
        }
    }
}

/// Connected client for `/api/live/{id}/ws` binary CBOR LiveObject frames.
pub struct LiveWsClient {
    stream: WebSocketStream<MaybeTlsStream<TcpStream>>,
}

impl LiveWsClient {
    pub async fn send(&mut self, message: &LiveClientMessage) -> Result<()> {
        let frame = encode_live_frame(message)?;

        self.stream.send(WsMessage::Binary(frame.into())).await?;

        Ok(())
    }

    pub async fn recv(&mut self, wait: Duration) -> Result<LiveServerMessage> {
        tokio::time::timeout(wait, async {
            loop {
                match self.stream.next().await {
                    Some(Ok(WsMessage::Binary(bytes))) => {
                        return Ok(decode_live_frame::<LiveServerMessage>(&bytes)?);
                    }
                    Some(Ok(WsMessage::Ping(payload))) => {
                        let _ = self.stream.send(WsMessage::Pong(payload)).await;
                    }
                    Some(Ok(WsMessage::Close(_))) | None => {
                        bail!("live websocket closed");
                    }
                    Some(Err(err)) => return Err(err.into()),
                    _ => {}
                }
            }
        })
        .await
        .context("timed out waiting for live websocket frame")?
    }
}

/// Parses an SSE body into `(event_name, data)` pairs.
pub fn parse_sse_events(body: &str) -> Vec<(String, String)> {
    let mut events = Vec::new();
    let mut current_event = "message".to_owned();
    let mut current_data = Vec::new();

    for line in body.lines() {
        if line.is_empty() {
            if !current_data.is_empty() {
                events.push((current_event.clone(), current_data.join("\n")));
                current_data.clear();
            }

            current_event = "message".to_owned();
        } else if let Some(ev) = line.strip_prefix("event:") {
            current_event = ev.trim().to_owned();
        } else if let Some(data) = line.strip_prefix("data:") {
            current_data.push(data.trim().to_owned());
        }
    }

    if !current_data.is_empty() {
        events.push((current_event, current_data.join("\n")));
    }

    events
}

/// Completes a browser OAuth authorization URL (such as the one printed by `canopy auth login --no-browser`).
pub async fn complete_cli_oauth_login(
    authorize_url: &str,
    server_origin: &str,
    persona: &str,
) -> Result<()> {
    let browser = TestHttpClient::new(server_origin, server_origin);

    let auth_resp = browser.get(authorize_url).await?;

    if !auth_resp.status().is_redirection() {
        bail!(
            "CLI authorize URL did not redirect ({}): {}",
            auth_resp.status(),
            auth_resp.text().await.unwrap_or_default()
        );
    }

    let location = auth_resp
        .headers()
        .get(LOCATION)
        .and_then(|v| v.to_str().ok())
        .context("missing Location from CLI /authorize")?
        .to_owned();

    let next_location = if location.starts_with("/oauth/consent?") {
        let consent_url = Url::parse(&format!("{server_origin}{location}"))?;
        let txn = consent_url
            .query_pairs()
            .find_map(|(k, v)| (k == "txn").then(|| v.into_owned()))
            .context("missing txn")?;

        let login_resp = browser
            .post_json(
                "/api/oauth/consent/login",
                &json!({ "txn": txn, "tenant_slug": "acme" }),
            )
            .await?;

        let login_json: Value = login_resp.json().await?;
        let idp_auth_url = login_json["authorization_url"]
            .as_str()
            .context("missing authorization_url")?;

        let mut idp_url = Url::parse(idp_auth_url)?;
        idp_url.query_pairs_mut().append_pair("persona", persona);

        let idp_resp = browser.get(idp_url.as_str()).await?;
        let cb_loc = idp_resp
            .headers()
            .get(LOCATION)
            .and_then(|v| v.to_str().ok())
            .context("missing IdP callback Location")?
            .to_owned();

        let cb_resp = browser.get(&cb_loc).await?;

        cb_resp
            .headers()
            .get(LOCATION)
            .and_then(|v| v.to_str().ok())
            .context("missing post-callback Location")?
            .to_owned()
    } else {
        let mut idp_url = Url::parse(&location)?;
        idp_url.query_pairs_mut().append_pair("persona", persona);

        let idp_resp = browser.get(idp_url.as_str()).await?;
        let cb_loc = idp_resp
            .headers()
            .get(LOCATION)
            .and_then(|v| v.to_str().ok())
            .context("missing IdP callback Location")?
            .to_owned();

        let cb_resp = browser.get(&cb_loc).await?;

        cb_resp
            .headers()
            .get(LOCATION)
            .and_then(|v| v.to_str().ok())
            .context("missing post-callback Location")?
            .to_owned()
    };

    let loopback_redirect = if next_location.starts_with("/oauth/consent?") {
        let consent_url = Url::parse(&format!("{server_origin}{next_location}"))?;
        let txn = consent_url
            .query_pairs()
            .find_map(|(k, v)| (k == "txn").then(|| v.into_owned()))
            .context("missing txn in consent redirect")?;

        let decision = browser
            .post_json(
                "/api/oauth/consent/decision",
                &json!({ "txn": txn, "approved": true }),
            )
            .await?;

        let decision_json: Value = decision.json().await?;

        decision_json["redirect_url"]
            .as_str()
            .context("missing redirect_url")?
            .to_owned()
    } else {
        next_location
    };

    let callback_resp = browser.get(&loopback_redirect).await?;

    if !callback_resp.status().is_success() {
        bail!(
            "CLI loopback callback failed ({}): {}",
            callback_resp.status(),
            callback_resp.text().await.unwrap_or_default()
        );
    }

    Ok(())
}

/// Extracts query parameters from a URL into a map.
pub fn query_params(raw_url: &str) -> Result<HashMap<String, String>> {
    let parsed = Url::parse(raw_url)?;

    Ok(parsed
        .query_pairs()
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect())
}

use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{Request, State},
    http::{HeaderMap, HeaderValue, StatusCode, Uri, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
};
use axum_extra::headers::{Header, Origin};
use canopy_services::oauth::{AuthenticatedOAuthPrincipal, OAuthError, OAuthResourceService};
use rmcp::{
    ErrorData as McpError, ServerHandler,
    model::{
        CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, Implementation,
        ListToolsResult, PaginatedRequestParams, ProtocolVersion, ServerCapabilities, ServerConfig,
        Tool,
    },
    service::{RequestContext, RoleServer},
    transport::streamable_http_server::{
        StreamableHttpServerConfig, StreamableHttpService, session::never::NeverSessionManager,
    },
};
use serde::Serialize;

use crate::routes::extractors::origin::RequestOrigins;

const HEADER_MCP_PROTOCOL_VERSION: &str = "mcp-protocol-version";
const REQUIRED_MCP_SCOPE: &str = "mcp:access";

#[derive(Clone)]
struct McpMiddlewareState {
    oauth: Arc<OAuthResourceService>,
    origins: RequestOrigins,
}

#[derive(Clone)]
struct CanopyMcpServer;

impl ServerHandler for CanopyMcpServer {
    fn get_info(&self) -> ServerConfig {
        let mut info = ServerConfig::new(ServerCapabilities::builder().enable_tools().build());
        info.server_info = Implementation::new("canopy", env!("CARGO_PKG_VERSION"));
        info.protocol_version = ProtocolVersion::LATEST;
        info.instructions =
            Some("Canopy MCP server for authenticated tenant plugin access.".into());

        info
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, McpError> {
        let schema: serde_json::Map<String, serde_json::Value> =
            serde_json::from_value(serde_json::json!({
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }))
            .unwrap_or_default();

        let whoami = Tool::new(
            "canopy_whoami",
            "Returns the authenticated Canopy tenant, user, client, and granted scopes.",
            Arc::new(schema),
        );

        Ok(ListToolsResult::with_all_items(vec![whoami]))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpError> {
        if request.name.as_ref() != "canopy_whoami" {
            return Err(McpError::invalid_params(
                format!("unknown tool: {}", request.name),
                None,
            ));
        }

        let parts = context
            .extensions
            .get::<axum::http::request::Parts>()
            .ok_or_else(|| McpError::internal_error("missing HTTP request context", None))?;

        let principal = parts
            .extensions
            .get::<AuthenticatedOAuthPrincipal>()
            .ok_or_else(|| McpError::internal_error("missing authenticated principal", None))?;

        let payload = serde_json::json!({
            "tenant_id": principal.tenant_id.to_string(),
            "user_id": principal.user_id.to_string(),
            "grant_id": principal.grant_id.to_string(),
            "client_id": principal.client_id,
            "scopes": principal.scopes,
        });

        Ok(CallToolResult::success(vec![ContentBlock::text(payload.to_string())]).into())
    }
}

/// RFC 9728 OAuth Protected Resource Metadata document for the `/mcp` resource server.
#[derive(Serialize)]
struct ProtectedResourceMetadata {
    resource: String,
    authorization_servers: Vec<String>,
    bearer_methods_supported: Vec<&'static str>,
    scopes_supported: Vec<&'static str>,
}

impl From<&OAuthResourceService> for ProtectedResourceMetadata {
    fn from(oauth: &OAuthResourceService) -> Self {
        Self {
            resource: oauth.mcp_resource(),
            authorization_servers: vec![oauth.issuer().to_owned()],
            bearer_methods_supported: vec!["header"],
            scopes_supported: oauth.mcp_scopes().to_vec(),
        }
    }
}

async fn protected_resource_metadata(
    State(oauth): State<Arc<OAuthResourceService>>,
) -> impl IntoResponse {
    Json(ProtectedResourceMetadata::from(oauth.as_ref()))
}

/// Builds the `/mcp` Streamable HTTP router and its RFC 9728 protected resource metadata endpoints.
pub fn router(oauth: Arc<OAuthResourceService>, origins: RequestOrigins) -> Router {
    let mut config = StreamableHttpServerConfig::default();
    config.legacy_session_mode = false;
    config.json_response = true;
    config.allowed_origins = vec![oauth.issuer().to_owned()];

    if let Ok(uri) = oauth.issuer().parse::<Uri>()
        && let Some(authority) = uri.authority()
    {
        let authority_str = authority.as_str().to_owned();
        let host = authority.host().to_owned();

        if !config.allowed_hosts.contains(&authority_str) {
            config.allowed_hosts.push(authority_str);
        }

        if !config.allowed_hosts.contains(&host) {
            config.allowed_hosts.push(host);
        }
    }

    let mcp_service = StreamableHttpService::new(
        || Ok(CanopyMcpServer),
        Arc::new(NeverSessionManager::default()),
        config,
    );

    let middleware_state = McpMiddlewareState {
        oauth: oauth.clone(),
        origins,
    };

    let protected_mcp =
        Router::new()
            .nest_service("/mcp", mcp_service)
            .layer(middleware::from_fn_with_state(
                middleware_state,
                require_mcp_origin_and_oauth,
            ));

    Router::new()
        .route(
            "/.well-known/oauth-protected-resource",
            get(protected_resource_metadata),
        )
        .route(
            "/.well-known/oauth-protected-resource/mcp",
            get(protected_resource_metadata),
        )
        .with_state(oauth)
        .merge(protected_mcp)
}

async fn require_mcp_origin_and_oauth(
    State(state): State<McpMiddlewareState>,
    mut request: Request,
    next: Next,
) -> Response {
    if !origin_allowed(request.headers(), &state.origins) {
        return (StatusCode::FORBIDDEN, "Origin is not allowed").into_response();
    }

    if let Some(version_header) = request.headers().get(HEADER_MCP_PROTOCOL_VERSION) {
        let valid = version_header
            .to_str()
            .ok()
            .is_some_and(|version| version == ProtocolVersion::LATEST.as_str());

        if !valid {
            return (
                StatusCode::BAD_REQUEST,
                format!(
                    "Unsupported MCP-Protocol-Version; only {} is supported",
                    ProtocolVersion::LATEST.as_str()
                ),
            )
                .into_response();
        }
    }

    let Some(token) = extract_bearer_token(request.headers()) else {
        return bearer_challenge_response(
            state.oauth.as_ref(),
            StatusCode::UNAUTHORIZED,
            None,
            "Authentication is required",
        );
    };

    let expected_resource = state.oauth.mcp_resource();

    let principal = match state
        .oauth
        .authenticate_bearer(token, &expected_resource, &[REQUIRED_MCP_SCOPE])
        .await
    {
        Ok(principal) => principal,
        Err(OAuthError::InvalidToken) => {
            return bearer_challenge_response(
                state.oauth.as_ref(),
                StatusCode::UNAUTHORIZED,
                Some("invalid_token"),
                "Access token is invalid or expired",
            );
        }
        Err(OAuthError::InsufficientScope) => {
            return bearer_challenge_response(
                state.oauth.as_ref(),
                StatusCode::FORBIDDEN,
                Some("insufficient_scope"),
                "Access token lacks required scope",
            );
        }
        Err(error) => {
            tracing::error!(%error, "MCP bearer authentication failed");

            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                "Authentication is unavailable",
            )
                .into_response();
        }
    };

    request.extensions_mut().insert(principal);

    next.run(request).await
}

fn origin_allowed(headers: &HeaderMap, allowed: &RequestOrigins) -> bool {
    let mut values = headers.get_all(header::ORIGIN).iter();

    let Some(first) = values.next() else {
        return allowed.allows(None);
    };

    if values.next().is_some() {
        return false;
    }

    let Ok(origin) = Origin::decode(&mut std::iter::once(first)) else {
        return false;
    };

    allowed.allows(Some(&origin))
}

fn extract_bearer_token(headers: &HeaderMap) -> Option<&str> {
    let mut values = headers.get_all(header::AUTHORIZATION).iter();
    let authorization = values.next()?.to_str().ok()?;

    if values.next().is_some() {
        return None;
    }

    let (scheme, token) = authorization.split_once(' ')?;

    if !scheme.eq_ignore_ascii_case("Bearer")
        || token.is_empty()
        || token.chars().any(char::is_whitespace)
    {
        return None;
    }

    Some(token)
}

fn bearer_challenge_response(
    oauth: &OAuthResourceService,
    status: StatusCode,
    error: Option<&str>,
    message: &'static str,
) -> Response {
    let metadata_url = format!("{}/.well-known/oauth-protected-resource", oauth.issuer());

    let challenge = match error {
        Some(code) => format!(
            "Bearer error=\"{code}\", resource_metadata=\"{metadata_url}\", scope=\"{REQUIRED_MCP_SCOPE}\""
        ),
        None => {
            format!("Bearer resource_metadata=\"{metadata_url}\", scope=\"{REQUIRED_MCP_SCOPE}\"")
        }
    };

    let mut response = (status, message).into_response();

    if let Ok(value) = HeaderValue::from_str(&challenge) {
        response
            .headers_mut()
            .insert(header::WWW_AUTHENTICATE, value);
    }

    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));

    response
}

#[cfg(test)]
mod tests;

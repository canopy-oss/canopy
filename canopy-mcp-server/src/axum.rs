//! Axum Streamable HTTP router and OAuth 2.1 Bearer middleware for [`CanopyMcpServer`].

use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{Request, State},
    http::{HeaderMap, HeaderValue, StatusCode, header, request::Parts},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
};
use canopy_services::{
    acp::AcpService,
    authn::AuthenticatedPrincipal,
    authn::oauth::PublicOrigin,
    authn::{BearerAuthError, BearerAuthService},
    bootstrap::BootstrapService,
    rpc::PluginService,
    user::UserService,
};
use rmcp::{
    model::ProtocolVersion,
    service::{RequestContext, RoleServer},
    transport::streamable_http_server::{
        StreamableHttpServerConfig, StreamableHttpService, session::never::NeverSessionManager,
    },
};

use crate::{CanopyMcpServer, PrincipalExtractor};

const HEADER_MCP_PROTOCOL_VERSION: &str = "mcp-protocol-version";
const REQUIRED_MCP_SCOPE: &str = "mcp:access";

/// Extracts [`AuthenticatedPrincipal`] from MCP extensions or Axum HTTP request [`Parts`].
#[derive(Clone, Copy, Debug, Default)]
pub struct AxumPrincipalExtractor;

impl PrincipalExtractor for AxumPrincipalExtractor {
    fn extract<'a>(
        &self,
        context: &'a RequestContext<RoleServer>,
    ) -> Option<&'a AuthenticatedPrincipal> {
        if let Some(principal) = context.extensions.get::<AuthenticatedPrincipal>() {
            return Some(principal);
        }

        context
            .extensions
            .get::<Parts>()
            .and_then(|parts| parts.extensions.get::<AuthenticatedPrincipal>())
    }
}

#[derive(Clone)]
struct McpMiddlewareState {
    bearer: Arc<BearerAuthService>,
    public_origin: Option<PublicOrigin>,
}

#[derive(Clone)]
struct MetadataState {
    bearer: Arc<BearerAuthService>,
    mcp_resource: String,
}

fn mcp_resource_uri(issuer: &str) -> String {
    format!("{issuer}/mcp")
}

async fn protected_resource_metadata(State(state): State<MetadataState>) -> Response {
    match state.bearer.resource_metadata(&state.mcp_resource) {
        Some(metadata) => Json(metadata).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

/// Builds the `/mcp` Streamable HTTP router and its RFC 9728 protected resource metadata endpoints.
pub fn router(
    bearer: Arc<BearerAuthService>,
    bootstrap: Arc<BootstrapService>,
    rpc: Arc<PluginService>,
    acp: Arc<AcpService>,
    users: Arc<UserService>,
    public_origin: Option<PublicOrigin>,
) -> Router {
    let mut config = StreamableHttpServerConfig::default();
    config.legacy_session_mode = false;
    config.json_response = true;

    config.allowed_origins = public_origin
        .as_ref()
        .map(|origin| vec![origin.as_str().to_owned()])
        .unwrap_or_default();

    let host_origin = public_origin
        .clone()
        .or_else(|| bearer.issuer().parse::<PublicOrigin>().ok());

    if let Some(origin) = host_origin {
        let authority = origin.authority().to_owned();
        let host = origin.host().to_owned();

        if !config.allowed_hosts.contains(&authority) {
            config.allowed_hosts.push(authority);
        }

        if !config.allowed_hosts.contains(&host) {
            config.allowed_hosts.push(host);
        }
    }

    let server = CanopyMcpServer::new(bootstrap, rpc, acp, users, Arc::new(AxumPrincipalExtractor));

    let mcp_service = StreamableHttpService::new(
        move || Ok(server.clone()),
        Arc::new(NeverSessionManager::default()),
        config,
    );

    let mcp_resource = mcp_resource_uri(bearer.issuer());

    let middleware_state = McpMiddlewareState {
        bearer: bearer.clone(),
        public_origin,
    };

    let protected_mcp =
        Router::new()
            .nest_service("/mcp", mcp_service)
            .layer(middleware::from_fn_with_state(
                middleware_state,
                require_mcp_origin_and_oauth,
            ));

    let (root_well_known, resource_well_known) = BearerAuthService::well_known_paths(&mcp_resource);

    let metadata_state = MetadataState {
        bearer,
        mcp_resource,
    };

    Router::new()
        .route(root_well_known, get(protected_resource_metadata))
        .route(&resource_well_known, get(protected_resource_metadata))
        .with_state(metadata_state)
        .merge(protected_mcp)
}

async fn require_mcp_origin_and_oauth(
    State(state): State<McpMiddlewareState>,
    mut request: Request,
    next: Next,
) -> Response {
    if !origin_allowed(request.headers(), state.public_origin.as_ref()) {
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
            state.bearer.as_ref(),
            StatusCode::UNAUTHORIZED,
            None,
            "Authentication is required",
        );
    };

    let principal = match state.bearer.authenticate_mcp(token).await {
        Ok(principal) => principal,
        Err(BearerAuthError::InvalidToken) => {
            return bearer_challenge_response(
                state.bearer.as_ref(),
                StatusCode::UNAUTHORIZED,
                Some("invalid_token"),
                "Access token is invalid or expired",
            );
        }
        Err(BearerAuthError::InsufficientScope) => {
            return bearer_challenge_response(
                state.bearer.as_ref(),
                StatusCode::FORBIDDEN,
                Some("insufficient_scope"),
                "Access token lacks required scope",
            );
        }
        Err(BearerAuthError::Internal(error)) => {
            tracing::error!(%error, "MCP bearer authentication failed");

            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                "Authentication is unavailable",
            )
                .into_response();
        }
    };

    let span = tracing::Span::current();

    span.record("tenant_id", tracing::field::display(principal.tenant_id));
    span.record("user_id", tracing::field::display(principal.user_id));
    span.record("auth", principal.authentication.kind());

    request.extensions_mut().insert(principal);

    next.run(request).await
}

fn origin_allowed(headers: &HeaderMap, allowed: Option<&PublicOrigin>) -> bool {
    let mut values = headers.get_all(header::ORIGIN).iter();

    let Some(first) = values.next() else {
        return true;
    };

    if values.next().is_some() {
        return false;
    }

    let Ok(raw) = first.to_str() else {
        return false;
    };

    allowed.is_some_and(|origin| origin.matches_origin_header(raw))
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
    bearer: &BearerAuthService,
    status: StatusCode,
    error: Option<&str>,
    message: &'static str,
) -> Response {
    let metadata_url = bearer.resource_metadata_url();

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

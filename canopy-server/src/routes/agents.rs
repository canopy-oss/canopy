//! Authenticated tenant agent management, transcript snapshot, and SSE streaming routes.

use std::{convert::Infallible, sync::Arc, time::Duration};

use axum::{
    Json, Router,
    extract::{FromRef, Path, State},
    http::StatusCode,
    response::{
        IntoResponse, Response,
        sse::{Event, KeepAlive, Sse},
    },
    routing::get,
};
use axum_extra::extract::WithRejection;
use canopy_protocol::{
    AcpSessionId, UserId,
    chrono::{DateTime, Utc},
};
use canopy_services::{
    acp::{
        AcpService, AcpServiceError, AcpSessionStatus, AcpSessionSummary, Agent,
        AgentStreamMessage, AgentSystemPrompt, AgentTransport, CreateAgent, InvalidAgentTransport,
        SessionUpdate, UpdateAgent,
    },
    tenant::{AccountDescription, AccountName},
};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use utoipa_axum::{router::OpenApiRouter, routes};

use super::{
    ApiError, ErrorResponse,
    extractors::session::{ApiAdminRead, ApiAdminWrite, ApiPrincipal},
    tenant::{ServiceAccountRoleWire, ServiceAccountStatusWire},
};

pub fn router<S>() -> OpenApiRouter<S>
where
    S: Clone + Send + Sync + 'static,
    Arc<AcpService>: FromRef<S>,
{
    super::no_store(
        OpenApiRouter::default()
            .routes(routes!(list_agents, create_agent))
            .routes(routes!(get_agent, update_agent, delete_agent))
            .routes(routes!(list_agent_sessions))
            .routes(routes!(get_agent_transcript))
            .routes(routes!(cancel_agent_session)),
    )
}

/// Mounts the SSE transcript streaming endpoint outside the JSON OpenAPI router.
pub fn stream_router(acp: Arc<AcpService>) -> Router {
    Router::new()
        .route(
            "/api/agents/sessions/{session_id}/transcript/stream",
            get(stream_agent_transcript),
        )
        .with_state(acp)
}

impl From<InvalidAgentTransport> for ApiError {
    fn from(error: InvalidAgentTransport) -> Self {
        let message = match error {
            InvalidAgentTransport::InvalidEndpointUrl => "Agent endpoint URL is invalid",
            InvalidAgentTransport::UnsupportedScheme => {
                "Agent endpoint URL must use http, https, ws, or wss"
            }
            InvalidAgentTransport::EmptyCommand => "Agent stdio command must not be empty",
            InvalidAgentTransport::InvalidMcpTokenTtl => {
                "Agent MCP token TTL must be greater than zero"
            }
            InvalidAgentTransport::StdioNotAllowed => {
                "Agent stdio transport is disabled on this server"
            }
            InvalidAgentTransport::InsecureEndpointNotAllowed => {
                "Agent endpoint URL must use https or wss"
            }
            InvalidAgentTransport::DisallowedEndpointHost => "Agent endpoint host is not permitted",
        };

        Self::new(StatusCode::BAD_REQUEST, message)
    }
}

impl From<AcpServiceError> for ApiError {
    fn from(error: AcpServiceError) -> Self {
        match error {
            AcpServiceError::NotFound => Self::new(StatusCode::NOT_FOUND, "Not found"),
            AcpServiceError::Forbidden => {
                Self::new(StatusCode::FORBIDDEN, "Tenant management role required")
            }
            AcpServiceError::InsufficientScope(_) => {
                Self::new(StatusCode::FORBIDDEN, "Insufficient scope")
            }
            AcpServiceError::InvalidAgentTransport(error) => error.into(),
            AcpServiceError::Conflict => Self::new(StatusCode::CONFLICT, "Conflict"),
            AcpServiceError::Transport(error) => {
                tracing::warn!(%error, "agent transcript transport failed");

                Self::new(StatusCode::BAD_GATEWAY, "Agent transport unavailable")
            }
            AcpServiceError::Internal(error) => {
                tracing::error!(%error, "agent transcript request failed");

                Self::new(StatusCode::INTERNAL_SERVER_ERROR, "Internal server error")
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
enum AgentSessionStatusWire {
    Creating,
    Ready,
    Failed,
}

impl From<AcpSessionStatus> for AgentSessionStatusWire {
    fn from(value: AcpSessionStatus) -> Self {
        match value {
            AcpSessionStatus::Creating => Self::Creating,
            AcpSessionStatus::Ready => Self::Ready,
            AcpSessionStatus::Failed => Self::Failed,
        }
    }
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
struct AgentSessionResponse {
    #[schema(value_type = String, format = Uuid)]
    id: AcpSessionId,
    #[schema(value_type = String, format = Uuid)]
    agent_id: UserId,
    status: AgentSessionStatusWire,
    #[schema(value_type = String, format = DateTime)]
    created_at: DateTime<Utc>,
}

impl From<AcpSessionSummary> for AgentSessionResponse {
    fn from(value: AcpSessionSummary) -> Self {
        Self {
            id: value.id,
            agent_id: value.agent_user_id,
            status: value.status.into(),
            created_at: value.created_at,
        }
    }
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
struct AgentSessionListResponse {
    sessions: Vec<AgentSessionResponse>,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
struct AgentTransportKeyValueWire {
    name: String,
    value: String,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum AgentTransportRequest {
    AcpHttp {
        endpoint_url: String,
        #[serde(default)]
        #[schema(nullable = false)]
        bearer_token: Option<String>,
        #[serde(default)]
        headers: Vec<AgentTransportKeyValueWire>,
        #[serde(default)]
        #[schema(nullable = false)]
        mcp_token_ttl_seconds: Option<u64>,
    },
    AcpStdio {
        command: String,
        #[serde(default)]
        args: Vec<String>,
        #[serde(default)]
        env: Vec<AgentTransportKeyValueWire>,
        #[serde(default)]
        #[schema(nullable = false)]
        mcp_token_ttl_seconds: Option<u64>,
    },
}

impl TryFrom<AgentTransportRequest> for AgentTransport {
    type Error = ApiError;

    fn try_from(value: AgentTransportRequest) -> Result<Self, Self::Error> {
        let result = match value {
            AgentTransportRequest::AcpHttp {
                endpoint_url,
                bearer_token,
                headers,
                mcp_token_ttl_seconds,
            } => Self::acp_http(
                endpoint_url,
                bearer_token,
                headers.into_iter().map(|h| (h.name, h.value)).collect(),
                mcp_token_ttl_seconds,
            ),
            AgentTransportRequest::AcpStdio {
                command,
                args,
                env,
                mcp_token_ttl_seconds,
            } => Self::acp_stdio(
                command,
                args,
                env.into_iter().map(|e| (e.name, e.value)).collect(),
                mcp_token_ttl_seconds,
            ),
        };

        result.map_err(Into::into)
    }
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
enum AgentTransportResponse {
    AcpHttp {
        endpoint_url: String,
        has_bearer_token: bool,
        header_names: Vec<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        #[schema(nullable = false)]
        mcp_token_ttl_seconds: Option<u64>,
    },
    AcpStdio {
        command: String,
        args: Vec<String>,
        env_names: Vec<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        #[schema(nullable = false)]
        mcp_token_ttl_seconds: Option<u64>,
    },
}

impl From<AgentTransport> for AgentTransportResponse {
    fn from(value: AgentTransport) -> Self {
        match value {
            AgentTransport::AcpHttp {
                endpoint_url,
                bearer_token,
                headers,
                mcp_token_ttl_seconds,
            } => Self::AcpHttp {
                endpoint_url: endpoint_url.into(),
                has_bearer_token: bearer_token.is_some(),
                header_names: headers.into_iter().map(|(name, _)| name).collect(),
                mcp_token_ttl_seconds: mcp_token_ttl_seconds.map(std::num::NonZeroU64::get),
            },
            AgentTransport::AcpStdio {
                command,
                args,
                env,
                mcp_token_ttl_seconds,
            } => Self::AcpStdio {
                command,
                args,
                env_names: env.into_iter().map(|(name, _)| name).collect(),
                mcp_token_ttl_seconds: mcp_token_ttl_seconds.map(std::num::NonZeroU64::get),
            },
        }
    }
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
struct CreateAgentRequest {
    display_name: String,
    #[serde(default)]
    #[schema(nullable = false)]
    description: Option<String>,
    #[serde(default)]
    #[schema(nullable = false)]
    system_prompt: Option<String>,
    transport: AgentTransportRequest,
    role: ServiceAccountRoleWire,
}

impl TryFrom<CreateAgentRequest> for CreateAgent {
    type Error = ApiError;

    fn try_from(value: CreateAgentRequest) -> Result<Self, Self::Error> {
        let display_name = AccountName::try_from(value.display_name)
            .map_err(|_| ApiError::new(StatusCode::BAD_REQUEST, "Invalid agent name"))?;

        let description = value
            .description
            .map(AccountDescription::try_from)
            .transpose()
            .map_err(|_| ApiError::new(StatusCode::BAD_REQUEST, "Invalid agent description"))?;

        let system_prompt = value
            .system_prompt
            .map(AgentSystemPrompt::try_from)
            .transpose()
            .map_err(|_| ApiError::new(StatusCode::BAD_REQUEST, "Invalid agent system prompt"))?;

        let transport = value.transport.try_into()?;

        Ok(Self {
            display_name,
            description,
            system_prompt,
            transport,
            role: value.role.into(),
        })
    }
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
struct UpdateAgentRequest {
    #[serde(default)]
    #[schema(nullable = false)]
    display_name: Option<String>,
    #[serde(default)]
    #[schema(nullable = false)]
    description: Option<String>,
    #[serde(default)]
    clear_description: bool,
    #[serde(default)]
    #[schema(nullable = false)]
    system_prompt: Option<String>,
    #[serde(default)]
    clear_system_prompt: bool,
    #[serde(default)]
    #[schema(nullable = false)]
    transport: Option<AgentTransportRequest>,
    #[serde(default)]
    #[schema(nullable = false)]
    role: Option<ServiceAccountRoleWire>,
    #[serde(default)]
    #[schema(nullable = false)]
    status: Option<ServiceAccountStatusWire>,
}

impl TryFrom<UpdateAgentRequest> for UpdateAgent {
    type Error = ApiError;

    fn try_from(value: UpdateAgentRequest) -> Result<Self, Self::Error> {
        if value.clear_description && value.description.is_some() {
            return Err(ApiError::new(
                StatusCode::BAD_REQUEST,
                "Cannot set both description and clear_description",
            ));
        }

        if value.clear_system_prompt && value.system_prompt.is_some() {
            return Err(ApiError::new(
                StatusCode::BAD_REQUEST,
                "Cannot set both system_prompt and clear_system_prompt",
            ));
        }

        let display_name = value
            .display_name
            .map(AccountName::try_from)
            .transpose()
            .map_err(|_| ApiError::new(StatusCode::BAD_REQUEST, "Invalid agent name"))?;

        let description = if value.clear_description {
            Some(None)
        } else {
            value
                .description
                .map(AccountDescription::try_from)
                .transpose()
                .map_err(|_| ApiError::new(StatusCode::BAD_REQUEST, "Invalid agent description"))?
                .map(Some)
        };

        let system_prompt = if value.clear_system_prompt {
            Some(None)
        } else {
            value
                .system_prompt
                .map(AgentSystemPrompt::try_from)
                .transpose()
                .map_err(|_| ApiError::new(StatusCode::BAD_REQUEST, "Invalid agent system prompt"))?
                .map(Some)
        };

        let transport = value.transport.map(TryInto::try_into).transpose()?;

        Ok(Self {
            display_name,
            description,
            system_prompt,
            transport,
            role: value.role.map(Into::into),
            status: value.status.map(Into::into),
        })
    }
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
struct AgentResponse {
    #[schema(value_type = Uuid)]
    id: UserId,
    display_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    system_prompt: Option<String>,
    transport: AgentTransportResponse,
    role: ServiceAccountRoleWire,
    status: ServiceAccountStatusWire,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false, value_type = Option<Uuid>)]
    created_by: Option<UserId>,
    #[schema(value_type = String, format = DateTime)]
    created_at: DateTime<Utc>,
}

impl From<Agent> for AgentResponse {
    fn from(value: Agent) -> Self {
        Self {
            id: value.id,
            display_name: value.display_name,
            description: value.description,
            system_prompt: value.system_prompt.map(Into::into),
            transport: value.transport.into(),
            role: value.role.into(),
            status: value.status.into(),
            created_by: value.created_by,
            created_at: value.created_at,
        }
    }
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
struct AgentListResponse {
    agents: Vec<AgentResponse>,
}

impl From<Vec<Agent>> for AgentListResponse {
    fn from(value: Vec<Agent>) -> Self {
        Self {
            agents: value.into_iter().map(Into::into).collect(),
        }
    }
}

/// List tenant agents.
#[utoipa::path(
    get,
    path = "/api/agents",
    tag = "agents",
    operation_id = "list_agents",
    security(("session" = []), ("bearer" = [])),
    responses(
        (status = 200, description = "Tenant agents", body = AgentListResponse),
        (status = 401, description = "Authentication required", body = ErrorResponse),
        (status = 403, description = "Tenant management role required", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse),
    )
)]
async fn list_agents(
    principal: ApiPrincipal<ApiAdminRead>,
    State(service): State<Arc<AcpService>>,
) -> Result<Json<AgentListResponse>, ApiError> {
    let agents = service.list_agents(&principal).await?;

    Ok(Json(agents.into()))
}

/// Create a tenant agent.
#[utoipa::path(
    post,
    path = "/api/agents",
    tag = "agents",
    operation_id = "create_agent",
    request_body = CreateAgentRequest,
    security(("session" = []), ("bearer" = [])),
    responses(
        (status = 201, description = "Created agent", body = AgentResponse),
        (status = 400, description = "Invalid request", body = ErrorResponse),
        (status = 401, description = "Authentication required", body = ErrorResponse),
        (status = 403, description = "Tenant management role required", body = ErrorResponse),
        (status = 413, description = "Body too large", body = ErrorResponse),
        (status = 415, description = "Expected JSON", body = ErrorResponse),
        (status = 422, description = "Invalid request fields", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse),
    )
)]
async fn create_agent(
    principal: ApiPrincipal<ApiAdminWrite>,
    State(service): State<Arc<AcpService>>,
    WithRejection(Json(request), _): WithRejection<Json<CreateAgentRequest>, ApiError>,
) -> Result<(StatusCode, Json<AgentResponse>), ApiError> {
    let created = service
        .create_agent(&principal, request.try_into()?)
        .await?;

    Ok((StatusCode::CREATED, Json(created.into())))
}

/// Read a tenant agent.
#[utoipa::path(
    get,
    path = "/api/agents/{id}",
    tag = "agents",
    operation_id = "get_agent",
    params(("id" = Uuid, Path, description = "Agent identifier")),
    security(("session" = []), ("bearer" = [])),
    responses(
        (status = 200, description = "Tenant agent", body = AgentResponse),
        (status = 400, description = "Invalid request", body = ErrorResponse),
        (status = 401, description = "Authentication required", body = ErrorResponse),
        (status = 403, description = "Tenant management role required", body = ErrorResponse),
        (status = 404, description = "Not found", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse),
    )
)]
async fn get_agent(
    principal: ApiPrincipal<ApiAdminRead>,
    State(service): State<Arc<AcpService>>,
    WithRejection(Path(id), _): WithRejection<Path<UserId>, ApiError>,
) -> Result<Json<AgentResponse>, ApiError> {
    let agent = service.get_agent(&principal, id).await?;

    Ok(Json(agent.into()))
}

/// Update a tenant agent.
#[utoipa::path(
    patch,
    path = "/api/agents/{id}",
    tag = "agents",
    operation_id = "update_agent",
    params(("id" = Uuid, Path, description = "Agent identifier")),
    request_body = UpdateAgentRequest,
    security(("session" = []), ("bearer" = [])),
    responses(
        (status = 200, description = "Updated agent", body = AgentResponse),
        (status = 400, description = "Invalid request", body = ErrorResponse),
        (status = 401, description = "Authentication required", body = ErrorResponse),
        (status = 403, description = "Tenant management role required", body = ErrorResponse),
        (status = 404, description = "Not found", body = ErrorResponse),
        (status = 413, description = "Body too large", body = ErrorResponse),
        (status = 415, description = "Expected JSON", body = ErrorResponse),
        (status = 422, description = "Invalid request fields", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse),
    )
)]
async fn update_agent(
    principal: ApiPrincipal<ApiAdminWrite>,
    State(service): State<Arc<AcpService>>,
    WithRejection(Path(id), _): WithRejection<Path<UserId>, ApiError>,
    WithRejection(Json(request), _): WithRejection<Json<UpdateAgentRequest>, ApiError>,
) -> Result<Json<AgentResponse>, ApiError> {
    let updated = service
        .update_agent(&principal, id, request.try_into()?)
        .await?;

    Ok(Json(updated.into()))
}

/// Delete a tenant agent.
#[utoipa::path(
    delete,
    path = "/api/agents/{id}",
    tag = "agents",
    operation_id = "delete_agent",
    params(("id" = Uuid, Path, description = "Agent identifier")),
    security(("session" = []), ("bearer" = [])),
    responses(
        (status = 204, description = "Agent deleted"),
        (status = 400, description = "Invalid request", body = ErrorResponse),
        (status = 401, description = "Authentication required", body = ErrorResponse),
        (status = 403, description = "Tenant management role required", body = ErrorResponse),
        (status = 404, description = "Not found", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse),
    )
)]
async fn delete_agent(
    principal: ApiPrincipal<ApiAdminWrite>,
    State(service): State<Arc<AcpService>>,
    WithRejection(Path(id), _): WithRejection<Path<UserId>, ApiError>,
) -> Result<StatusCode, ApiError> {
    service.delete_agent(&principal, id).await?;

    Ok(StatusCode::NO_CONTENT)
}

/// List all ACP sessions for a tenant agent.
#[utoipa::path(
    get,
    path = "/api/agents/{id}/sessions",
    tag = "agents",
    operation_id = "list_agent_sessions",
    params(("id" = Uuid, Path, description = "Agent identifier")),
    security(("session" = []), ("bearer" = [])),
    responses(
        (status = 200, description = "Agent sessions", body = AgentSessionListResponse),
        (status = 400, description = "Invalid request", body = ErrorResponse),
        (status = 401, description = "Authentication required", body = ErrorResponse),
        (status = 403, description = "Tenant management role required", body = ErrorResponse),
        (status = 404, description = "Not found", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse),
    )
)]
async fn list_agent_sessions(
    principal: ApiPrincipal<ApiAdminRead>,
    State(service): State<Arc<AcpService>>,
    WithRejection(Path(id), _): WithRejection<Path<UserId>, ApiError>,
) -> Result<Json<AgentSessionListResponse>, ApiError> {
    let sessions = service
        .list_sessions(&principal, id)
        .await?
        .into_iter()
        .map(Into::into)
        .collect();

    Ok(Json(AgentSessionListResponse { sessions }))
}

/// Fetch an agent session transcript snapshot as JSON.
#[utoipa::path(
    get,
    path = "/api/agents/sessions/{session_id}/transcript",
    tag = "agents",
    operation_id = "get_agent_transcript",
    params(("session_id" = Uuid, Path, description = "Agent session identifier")),
    security(("session" = []), ("bearer" = [])),
    responses(
        (status = 200, description = "Agent transcript snapshot", body = Vec<serde_json::Value>),
        (status = 400, description = "Invalid request", body = ErrorResponse),
        (status = 401, description = "Authentication required", body = ErrorResponse),
        (status = 403, description = "Tenant management role required", body = ErrorResponse),
        (status = 404, description = "Not found", body = ErrorResponse),
        (status = 502, description = "Agent transport unavailable", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse),
    )
)]
async fn get_agent_transcript(
    principal: ApiPrincipal<ApiAdminRead>,
    State(service): State<Arc<AcpService>>,
    WithRejection(Path(session_id), _): WithRejection<Path<AcpSessionId>, ApiError>,
) -> Result<Json<Vec<SessionUpdate>>, ApiError> {
    let events = service.get_transcript(&principal, session_id).await?;

    Ok(Json(events))
}

/// Cancel an active agent session turn and clear its active event subscriptions.
#[utoipa::path(
    post,
    path = "/api/agents/sessions/{session_id}/cancel",
    tag = "agents",
    operation_id = "cancel_agent_session",
    params(("session_id" = Uuid, Path, description = "Agent session identifier")),
    security(("session" = []), ("bearer" = [])),
    responses(
        (status = 204, description = "Agent session canceled"),
        (status = 400, description = "Invalid request", body = ErrorResponse),
        (status = 401, description = "Authentication required", body = ErrorResponse),
        (status = 403, description = "Tenant management role required", body = ErrorResponse),
        (status = 404, description = "Not found", body = ErrorResponse),
        (status = 502, description = "Agent transport unavailable", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse),
    )
)]
async fn cancel_agent_session(
    principal: ApiPrincipal<ApiAdminWrite>,
    State(service): State<Arc<AcpService>>,
    WithRejection(Path(session_id), _): WithRejection<Path<AcpSessionId>, ApiError>,
) -> Result<StatusCode, ApiError> {
    service.cancel_session(&principal, session_id).await?;

    Ok(StatusCode::NO_CONTENT)
}

/// Stream an agent session's replayed history followed by live [`AgentStreamMessage`] frames over SSE.
async fn stream_agent_transcript(
    principal: ApiPrincipal<ApiAdminRead>,
    State(service): State<Arc<AcpService>>,
    WithRejection(Path(session_id), _): WithRejection<Path<AcpSessionId>, ApiError>,
) -> Result<Response, ApiError> {
    let stream = service.stream_transcript(&principal, session_id).await?;

    let sse_span = tracing::info_span!(
        parent: None,
        "sse_agent_transcript",
        tenant_id = %principal.tenant_id,
        user_id = %principal.user_id,
        %session_id,
    );

    sse_span.follows_from(tracing::Span::current());

    let events = stream.map(move |item| {
        sse_span.in_scope(|| {
            let frame = match item {
                Ok(
                    frame @ (AgentStreamMessage::Event { .. } | AgentStreamMessage::ReplayComplete),
                ) => frame,
                Ok(AgentStreamMessage::Error { message }) => {
                    tracing::warn!(%session_id, %message, "agent SSE stream error message");

                    sanitized_stream_error()
                }
                Err(error) => {
                    tracing::warn!(%session_id, %error, "agent SSE stream error");

                    sanitized_stream_error()
                }
            };

            Ok::<Event, Infallible>(sse_message(&frame))
        })
    });

    let sse = Sse::new(events).keep_alive(KeepAlive::new().interval(Duration::from_secs(15)));

    Ok(sse.into_response())
}

fn sanitized_stream_error() -> AgentStreamMessage {
    AgentStreamMessage::Error {
        message: "Agent stream interrupted".to_owned(),
    }
}

fn sse_message(frame: &AgentStreamMessage) -> Event {
    Event::default().json_data(frame).unwrap_or_else(|_| {
        Event::default()
            .json_data(sanitized_stream_error())
            .expect("static error frame serializes")
    })
}

#[cfg(test)]
mod tests;

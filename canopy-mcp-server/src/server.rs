use std::sync::Arc;

use canopy_protocol::{AcpSubscriptionId, JsonObject, rpc::RpcRequest};
use canopy_services::{
    acp::{AcpEventSubscription, AcpService},
    authn::AuthenticatedPrincipal as CanopyPrincipal,
    bootstrap::BootstrapService,
    rpc::{IdempotencyKey, PluginInstanceId, PluginService},
};
use rmcp::{
    ErrorData as McpError, ServerHandler,
    handler::server::{
        common::FromContextPart, router::tool::ToolRouter, tool::ToolCallContext,
        wrapper::Parameters,
    },
    model::{
        CallToolRequestParams, CallToolResponse, CallToolResult, Implementation, ListToolsResult,
        PaginatedRequestParams, ProtocolVersion, ServerCapabilities, ServerConfig,
    },
    service::{RequestContext, RoleServer},
    tool, tool_router,
};
use schemars::JsonSchema;
use serde::Deserialize;

use crate::{PrincipalExtractor, error::json_result};

/// MCP server handler providing core Canopy tools and agent-session event subscription tools.
#[derive(Clone)]
pub struct CanopyMcpServer {
    bootstrap: Arc<BootstrapService>,
    rpc: Arc<PluginService>,
    acp: Arc<AcpService>,
    principal_extractor: Arc<dyn PrincipalExtractor>,
    base_router: ToolRouter<Self>,
    agent_router: ToolRouter<Self>,
}

impl CanopyMcpServer {
    pub fn new(
        bootstrap: Arc<BootstrapService>,
        rpc: Arc<PluginService>,
        acp: Arc<AcpService>,
        principal_extractor: Arc<dyn PrincipalExtractor>,
    ) -> Self {
        let base_router = Self::base_tool_router();
        let agent_router = base_router.clone() + Self::agent_tool_router();

        Self {
            bootstrap,
            rpc,
            acp,
            principal_extractor,
            base_router,
            agent_router,
        }
    }

    fn get_tool_router(&self, context: &RequestContext<RoleServer>) -> &ToolRouter<Self> {
        let is_agent_session = self
            .principal_extractor
            .extract(context)
            .and_then(CanopyPrincipal::acp_session_id)
            .is_some();

        if is_agent_session {
            &self.agent_router
        } else {
            &self.base_router
        }
    }
}

struct AuthenticatedPrincipal(CanopyPrincipal);

impl FromContextPart<ToolCallContext<'_, CanopyMcpServer>> for AuthenticatedPrincipal {
    fn from_context_part(context: &mut ToolCallContext<CanopyMcpServer>) -> Result<Self, McpError> {
        context
            .service
            .principal_extractor
            .extract(&context.request_context)
            .cloned()
            .map(Self)
            .ok_or_else(|| McpError::internal_error("missing authenticated principal", None))
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct DescribePluginArgs {
    #[schemars(
        with = "String",
        description = "UUID of the plugin instance to inspect."
    )]
    instance_id: PluginInstanceId,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct InvokePluginArgs {
    #[schemars(with = "String", description = "Plugin instance_id to invoke.")]
    instance_id: PluginInstanceId,
    #[schemars(description = "Method name from canopy_describe_plugin_rpc for this instance_id.")]
    method: String,
    #[serde(default)]
    #[schemars(
        description = "Arguments matching the method's input_schema from canopy_describe_plugin_rpc; omit or pass {} if the method takes no parameters"
    )]
    args: Option<serde_json::Map<String, serde_json::Value>>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct SubscribeEventsArgs {
    #[schemars(
        with = "String",
        description = "UUID of the plugin instance whose events should wake this agent session."
    )]
    plugin_instance_id: PluginInstanceId,
    #[serde(default)]
    #[schemars(
        description = "Optional event name to match; omit to match all events from the plugin instance."
    )]
    event_name: Option<String>,
    #[serde(default)]
    #[schemars(
        description = "Optional JSON object of exact-match top-level key/value predicates applied to the event payload."
    )]
    filter: Option<JsonObject>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct ListEventSubscriptionsArgs {
    #[serde(default)]
    #[schemars(
        with = "Option<String>",
        description = "Optional plugin instance UUID to filter subscriptions; omit to list all subscriptions for this agent session."
    )]
    plugin_instance_id: Option<PluginInstanceId>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct UnsubscribeEventsArgs {
    #[schemars(
        with = "String",
        description = "UUID of the event subscription to remove."
    )]
    subscription_id: AcpSubscriptionId,
}

#[tool_router(router = base_tool_router)]
impl CanopyMcpServer {
    #[tool(
        name = "canopy_discover",
        description = "Returns the current user's profile and root plugin instance information.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn canopy_discover(
        &self,
        AuthenticatedPrincipal(principal): AuthenticatedPrincipal,
    ) -> Result<CallToolResult, McpError> {
        let result = self.bootstrap.client_bootstrap_info(&principal).await;

        json_result(result)
    }

    #[tool(
        name = "canopy_describe_plugin_rpc",
        description = "Returns a plugin object with instance_id, name, and version alongside the manifest description, config_schema, methods (name, description, input_schema), and events (name, description).",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn canopy_describe_plugin(
        &self,
        AuthenticatedPrincipal(principal): AuthenticatedPrincipal,
        Parameters(args): Parameters<DescribePluginArgs>,
    ) -> Result<CallToolResult, McpError> {
        let result = self
            .rpc
            .describe_instance(&principal, args.instance_id)
            .await;

        json_result(result)
    }

    #[tool(
        name = "canopy_invoke_plugin_rpc",
        description = "Invokes a method from canopy_describe_plugin_rpc on a plugin instance and returns its JSON response.",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    async fn canopy_invoke(
        &self,
        AuthenticatedPrincipal(principal): AuthenticatedPrincipal,
        Parameters(args): Parameters<InvokePluginArgs>,
    ) -> Result<CallToolResult, McpError> {
        let rpc_request = RpcRequest {
            function: args.method,
            data: serde_json::Value::Object(args.args.unwrap_or_default()),
        };

        let result = self
            .rpc
            .execute_rpc(
                &principal,
                args.instance_id,
                rpc_request,
                IdempotencyKey::generate(),
            )
            .await;

        json_result(result)
    }
}

#[tool_router(router = agent_tool_router)]
impl CanopyMcpServer {
    #[tool(
        name = "canopy_subscribe_events",
        description = "Subscribes this agent session to all future matching events from a plugin instance.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    async fn canopy_subscribe_events(
        &self,
        AuthenticatedPrincipal(principal): AuthenticatedPrincipal,
        Parameters(args): Parameters<SubscribeEventsArgs>,
    ) -> Result<CallToolResult, McpError> {
        let result = self
            .acp
            .subscribe_events(
                &principal,
                args.plugin_instance_id,
                AcpEventSubscription {
                    event_name: args.event_name,
                    filter: args.filter,
                },
            )
            .await;

        json_result(result)
    }

    #[tool(
        name = "canopy_list_event_subscriptions",
        description = "Lists active event subscriptions registered for this agent session.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn canopy_list_event_subscriptions(
        &self,
        AuthenticatedPrincipal(principal): AuthenticatedPrincipal,
        Parameters(args): Parameters<ListEventSubscriptionsArgs>,
    ) -> Result<CallToolResult, McpError> {
        let result = self
            .acp
            .list_subscriptions(&principal, args.plugin_instance_id)
            .await;

        json_result(result)
    }

    #[tool(
        name = "canopy_unsubscribe_events",
        description = "Removes an active event subscription owned by this agent session.",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn canopy_unsubscribe_events(
        &self,
        AuthenticatedPrincipal(principal): AuthenticatedPrincipal,
        Parameters(args): Parameters<UnsubscribeEventsArgs>,
    ) -> Result<CallToolResult, McpError> {
        let result = self
            .acp
            .unsubscribe_events(&principal, args.subscription_id)
            .await
            .map(|removed| serde_json::json!({ "removed": removed }));

        json_result(result)
    }
}

impl ServerHandler for CanopyMcpServer {
    fn get_info(&self) -> ServerConfig {
        let mut info = ServerConfig::new(ServerCapabilities::builder().enable_tools().build());
        info.server_info = Implementation::new("canopy", env!("CARGO_PKG_VERSION"));
        info.protocol_version = ProtocolVersion::LATEST;
        info.instructions = Some("Canopy MCP server for tenant plugin graph data access.".into());

        info
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, McpError> {
        Ok(ListToolsResult::with_all_items(
            self.get_tool_router(&context).list_all(),
        ))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpError> {
        let router = self.get_tool_router(&context);
        let tool_context = ToolCallContext::new(self, request, context);

        router.call(tool_context).await
    }
}

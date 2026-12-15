use std::sync::Arc;

use canopy_protocol::rpc::RpcRequest;
use canopy_services::{
    bootstrap::BootstrapService,
    oauth::AuthenticatedOAuthPrincipal,
    rpc::{PluginInstanceId, PluginService},
};
use rmcp::{
    ErrorData as McpError, ServerHandler,
    handler::server::{
        common::FromContextPart, router::tool::ToolRouter, tool::ToolCallContext,
        wrapper::Parameters,
    },
    model::{CallToolResult, Implementation, ProtocolVersion, ServerCapabilities, ServerConfig},
    tool, tool_handler, tool_router,
};
use schemars::JsonSchema;
use serde::Deserialize;
use uuid::Uuid;

use crate::{ExtensionPrincipalExtractor, PrincipalExtractor, error::McpToolResult};

/// MCP server handler providing `canopy_discover`, `canopy_describe_plugin`, and `canopy_invoke`.
#[derive(Clone)]
pub struct CanopyMcpServer {
    bootstrap: Arc<BootstrapService>,
    rpc: Arc<PluginService>,
    principal_extractor: Arc<dyn PrincipalExtractor>,
    tool_router: ToolRouter<Self>,
}

impl CanopyMcpServer {
    pub fn new(bootstrap: Arc<BootstrapService>, rpc: Arc<PluginService>) -> Self {
        Self::with_principal_extractor(bootstrap, rpc, Arc::new(ExtensionPrincipalExtractor))
    }

    pub fn with_principal_extractor(
        bootstrap: Arc<BootstrapService>,
        rpc: Arc<PluginService>,
        principal_extractor: Arc<dyn PrincipalExtractor>,
    ) -> Self {
        Self {
            bootstrap,
            rpc,
            principal_extractor,
            tool_router: Self::tool_router(),
        }
    }
}

struct AuthenticatedPrincipal(AuthenticatedOAuthPrincipal);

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

#[tool_router]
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
        let result = self
            .bootstrap
            .client_bootstrap_info(principal.subject.tenant_id, principal.subject.user_id)
            .await;

        McpToolResult::from(result).into_result()
    }

    #[tool(
        name = "canopy_describe_plugin_rpc",
        description = "Returns a plugin object with instance_id, name, and version alongside the manifest description and methods with name, description, and input_schema.",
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
            .describe_instance(
                principal.subject.tenant_id,
                principal.subject.user_id,
                args.instance_id,
            )
            .await;

        McpToolResult::from(result).into_result()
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
            request_id: Uuid::new_v4(),
            function: args.method,
            data: serde_json::Value::Object(args.args.unwrap_or_default()),
        };

        let result = self
            .rpc
            .execute_rpc(
                principal.subject.tenant_id,
                principal.subject.user_id,
                args.instance_id,
                rpc_request,
            )
            .await;

        McpToolResult::from(result).into_result()
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for CanopyMcpServer {
    fn get_info(&self) -> ServerConfig {
        let mut info = ServerConfig::new(ServerCapabilities::builder().enable_tools().build());
        info.server_info = Implementation::new("canopy", env!("CARGO_PKG_VERSION"));
        info.protocol_version = ProtocolVersion::LATEST;
        info.instructions = Some("Canopy MCP server for tenant plugin graph data access.".into());

        info
    }
}

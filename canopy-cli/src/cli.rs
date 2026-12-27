use std::path::PathBuf;

use canopy_client::{
    AccessToken, AuthorizeOptions, ClientError, LoginError, ProfileName, ProfileStoreError,
    ServerOrigin,
    api_types::{
        AgentTransportKeyValueWire, AgentTransportRequest, CreateAgentRequest,
        CreateApiTokenRequest, CreateServiceAccountRequest, CreateWebhookRequest,
        EnableDefaultPluginRequest, ServiceAccountRoleWire, ServiceAccountStatusWire,
        SetRootPluginRequest, UpdateAgentRequest, UpdateServiceAccountRequest,
    },
};
use canopy_protocol::{PluginName, PluginVersion};
use clap::{Args, Parser, Subcommand};

use crate::{
    add::{PluginAddError, PluginAddService},
    build::{BuildRequest, PluginBuildError, PluginBuildService},
    client::{CliClientError, CliContext},
    dev::{DevRequest, PluginDevError, run_dev_sandbox},
    scaffold::{PluginScaffoldError, PluginScaffoldService, ScaffoldRequest},
    tui::TuiError,
};

#[cfg(test)]
mod tests;

/// Top-level `canopy` command-line interface.
#[derive(Debug, Parser)]
#[command(name = "canopy", version, about = "Canopy workspace and plugin tools")]
pub struct Cli {
    /// Use a saved profile for this command.
    #[arg(long, global = true, env = "CANOPY_CLI_PROFILE")]
    pub profile: Option<ProfileName>,
    /// Optional server origin override.
    #[arg(long, global = true, env = "CANOPY_CLI_SERVER")]
    pub server: Option<ServerOrigin>,
    /// Optional bearer token override.
    #[arg(
        long,
        global = true,
        env = "CANOPY_CLI_ACCESS_TOKEN",
        hide_env_values = true
    )]
    pub token: Option<String>,
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Manage saved server profiles.
    Profile {
        #[command(subcommand)]
        command: ProfileCommand,
    },
    /// Manage the current Canopy login.
    Auth {
        #[command(subcommand)]
        command: AuthCommand,
    },
    /// Show the signed-in user.
    Whoami,
    /// Query workspace groups.
    Group {
        #[command(subcommand)]
        command: GroupCommand,
    },
    /// Manage tenant service accounts, API tokens, and inbound webhooks.
    ServiceAccount {
        #[command(subcommand)]
        command: ServiceAccountCommand,
    },
    /// Manage tenant agent users.
    Agent {
        #[command(subcommand)]
        command: AgentCommand,
    },
    Plugin {
        #[command(subcommand)]
        command: PluginCommand,
    },
    /// Launch the interactive terminal UI for the Canopy plugin graph.
    Tui,
}

#[derive(Debug, Subcommand)]
pub enum ProfileCommand {
    /// Show saved profiles.
    List,
}

#[derive(Debug, Subcommand)]
pub enum GroupCommand {
    /// List groups in the current workspace.
    List,
}

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
pub enum AccountRoleArg {
    Member,
    Admin,
}

impl From<AccountRoleArg> for ServiceAccountRoleWire {
    fn from(value: AccountRoleArg) -> Self {
        match value {
            AccountRoleArg::Member => Self::Member,
            AccountRoleArg::Admin => Self::Admin,
        }
    }
}

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
pub enum AccountStatusArg {
    Active,
    Inactive,
}

impl From<AccountStatusArg> for ServiceAccountStatusWire {
    fn from(value: AccountStatusArg) -> Self {
        match value {
            AccountStatusArg::Active => Self::Active,
            AccountStatusArg::Inactive => Self::Inactive,
        }
    }
}

/// Validated `Name=Value` CLI key-value argument for HTTP headers or environment variables.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyValueArg {
    pub name: String,
    pub value: String,
}

impl std::str::FromStr for KeyValueArg {
    type Err = String;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        let (name, value) = raw
            .split_once('=')
            .ok_or_else(|| "expected Name=Value format".to_owned())?;

        let name = name.trim();

        if name.is_empty() {
            return Err("name must not be empty".to_owned());
        }

        Ok(Self {
            name: name.to_owned(),
            value: value.to_owned(),
        })
    }
}

impl From<KeyValueArg> for AgentTransportKeyValueWire {
    fn from(value: KeyValueArg) -> Self {
        Self {
            name: value.name,
            value: value.value,
        }
    }
}

#[derive(Debug, Subcommand)]
pub enum ServiceAccountCommand {
    /// Create a new service account.
    Create {
        #[arg(long)]
        name: String,
        #[arg(long)]
        description: Option<String>,
        #[arg(long, value_enum, default_value = "member")]
        role: AccountRoleArg,
    },
    /// List service accounts in the current tenant.
    List,
    /// Show details for one service account.
    Get { id: uuid::Uuid },
    /// Update a service account.
    Update {
        id: uuid::Uuid,
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        description: Option<String>,
        #[arg(long)]
        clear_description: bool,
        #[arg(long, value_enum)]
        role: Option<AccountRoleArg>,
        #[arg(long, value_enum)]
        status: Option<AccountStatusArg>,
    },
    /// Delete a service account and revoke its API tokens.
    Delete { id: uuid::Uuid },
    /// Manage API tokens for a service account.
    Token {
        #[command(subcommand)]
        command: ServiceAccountTokenCommand,
    },
    /// Manage inbound webhooks for a service account.
    Webhook {
        #[command(subcommand)]
        command: ServiceAccountWebhookCommand,
    },
}

#[derive(Debug, Subcommand)]
pub enum AgentCommand {
    /// Create a new agent user backed by ACP over HTTP or stdio.
    Create {
        #[arg(long)]
        name: String,
        #[arg(long)]
        description: Option<String>,
        #[arg(long)]
        system_prompt: Option<String>,
        /// Remote ACP HTTP/SSE/WebSocket endpoint URL (mutually exclusive with --command).
        #[arg(long, required_unless_present = "command", conflicts_with = "command")]
        endpoint_url: Option<String>,
        #[arg(long, requires = "endpoint_url")]
        bearer_token: Option<String>,
        /// Custom HTTP header in `Name=Value` format (repeatable).
        #[arg(long = "header", requires = "endpoint_url")]
        headers: Vec<KeyValueArg>,
        /// Local ACP stdio command (mutually exclusive with --endpoint-url).
        #[arg(
            long,
            required_unless_present = "endpoint_url",
            conflicts_with = "endpoint_url"
        )]
        command: Option<String>,
        /// Command-line argument for `--command` (repeatable).
        #[arg(long = "arg", requires = "command")]
        args: Vec<String>,
        /// Environment variable for `--command` in `Name=Value` format (repeatable).
        #[arg(long = "env", requires = "command")]
        env: Vec<KeyValueArg>,
        #[arg(long)]
        mcp_token_ttl_seconds: Option<u64>,
        #[arg(long, value_enum, default_value = "member")]
        role: AccountRoleArg,
    },
    /// List agent users in the current tenant.
    List,
    /// Show details for one agent user.
    Get { id: uuid::Uuid },
    /// Update an agent user.
    Update {
        id: uuid::Uuid,
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        description: Option<String>,
        #[arg(long)]
        clear_description: bool,
        #[arg(long)]
        system_prompt: Option<String>,
        #[arg(long)]
        clear_system_prompt: bool,
        #[arg(long, group = "transport_target", conflicts_with = "command")]
        endpoint_url: Option<String>,
        #[arg(long, requires = "endpoint_url")]
        bearer_token: Option<String>,
        /// Custom HTTP header in `Name=Value` format (repeatable).
        #[arg(long = "header", requires = "endpoint_url")]
        headers: Vec<KeyValueArg>,
        #[arg(long, group = "transport_target", conflicts_with = "endpoint_url")]
        command: Option<String>,
        #[arg(long = "arg", requires = "command")]
        args: Vec<String>,
        #[arg(long = "env", requires = "command")]
        env: Vec<KeyValueArg>,
        #[arg(long, requires = "transport_target")]
        mcp_token_ttl_seconds: Option<u64>,
        #[arg(long, value_enum)]
        role: Option<AccountRoleArg>,
        #[arg(long, value_enum)]
        status: Option<AccountStatusArg>,
    },
    /// Delete an agent user.
    Delete { id: uuid::Uuid },
}

#[derive(Debug, Subcommand)]
pub enum ServiceAccountTokenCommand {
    /// Mint a new API token for a service account.
    Create {
        service_account_id: uuid::Uuid,
        #[arg(long)]
        name: String,
        /// Granted scope (repeatable, e.g. --scope api:read --scope mcp:access).
        #[arg(long = "scope", required = true)]
        scopes: Vec<canopy_protocol::Scope>,
        /// Optional RFC 3339 expiration timestamp (e.g. 2027-01-01T00:00:00Z).
        #[arg(long)]
        expires_at: Option<canopy_protocol::DateTime<canopy_protocol::Utc>>,
    },
    /// List API tokens issued for a service account.
    List { service_account_id: uuid::Uuid },
    /// Revoke an API token issued for a service account.
    Revoke {
        service_account_id: uuid::Uuid,
        token_id: uuid::Uuid,
    },
}

#[derive(Debug, Subcommand)]
pub enum ServiceAccountWebhookCommand {
    /// Create a new inbound webhook for a service account.
    Create {
        service_account_id: uuid::Uuid,
        #[arg(long)]
        name: String,
        #[arg(long)]
        plugin_instance_id: uuid::Uuid,
        #[arg(long)]
        function: String,
        /// Optional RFC 3339 expiration timestamp (e.g. 2027-01-01T00:00:00Z).
        #[arg(long)]
        expires_at: Option<canopy_protocol::DateTime<canopy_protocol::Utc>>,
    },
    /// List inbound webhooks owned by a service account.
    List { service_account_id: uuid::Uuid },
    /// Permanently delete an inbound webhook owned by a service account.
    Delete {
        service_account_id: uuid::Uuid,
        webhook_id: uuid::Uuid,
    },
}

#[derive(Debug, Subcommand)]
pub enum AuthCommand {
    /// Sign in through your browser.
    Login {
        #[arg(long)]
        server: ServerOrigin,
        /// Optional tenant slug to redirect directly to that tenant's SSO provider.
        #[arg(long)]
        tenant: Option<String>,
        /// Print the sign-in URL instead of opening the browser.
        #[arg(long)]
        no_browser: bool,
        /// Request tenant administration scopes (`api:admin:read`, `api:admin:write`).
        #[arg(long)]
        admin: bool,
    },
    /// Verify the saved login against the server.
    Status,
    /// Revoke the current CLI credentials.
    Logout,
}

#[derive(Debug, Subcommand)]
pub enum PluginCommand {
    /// Discover the root plugin from the client bootstrap API.
    Discover,
    /// Describe a plugin instance.
    Describe { instance_id: uuid::Uuid },
    /// Invoke a plugin function with a JSON argument value.
    Invoke {
        instance_id: uuid::Uuid,
        function: String,
        #[arg(long, default_value = "{}", value_parser = parse_json)]
        data: serde_json::Value,
    },
    /// Install a plugin from an npm package spec or local directory into the current tenant.
    Add {
        /// npm package spec (e.g. `@canopy/plugin-chat@1.0.0`) or local plugin directory.
        target: String,
    },
    /// List plugins installed in the current tenant.
    List,
    /// Remove an installed plugin from the current tenant.
    Remove { name: PluginName },
    /// Re-enable a server default plugin for the current tenant, removing any tenant override.
    Enable { name: PluginName },
    /// Instantiate an installed plugin as the current tenant's root plugin.
    SetRoot {
        name: PluginName,
        /// Optional JSON object configuration for the root plugin instance.
        #[arg(long, value_parser = parse_json_object)]
        config: Option<serde_json::Map<String, serde_json::Value>>,
    },
    /// Scaffold a new TypeScript/NSH Canopy plugin project.
    New(NewPluginArgs),
    /// Run a local hot-reloading plugin dev workbench without login or external services.
    Dev(DevArgs),
    /// Build an NSH frontend bundle and optional QuickJS server module into `dist/files/`.
    Build(BuildArgs),
}

#[derive(Debug, Args)]
pub struct NewPluginArgs {
    /// npm package name, such as `@acme/notes` or `my-notes`.
    pub name: PluginName,
    /// Target directory (defaults to `./<slug>`).
    #[arg(long, value_name = "DIRECTORY")]
    pub dir: Option<PathBuf>,
    /// Initial semantic version for the plugin.
    #[arg(long, default_value = "0.1.0")]
    pub version: PluginVersion,
    /// Path to a local `@canopy-oss/plugin-sdk` directory (for monorepo or offline development).
    #[arg(long, value_name = "PATH")]
    pub plugin_sdk: Option<PathBuf>,
}

impl From<NewPluginArgs> for ScaffoldRequest {
    fn from(args: NewPluginArgs) -> Self {
        Self {
            name: args.name,
            version: args.version,
            dir: args.dir,
            plugin_sdk: args.plugin_sdk,
        }
    }
}

#[derive(Debug, Args)]
pub struct DevArgs {
    /// Path to `package.json` or its containing directory (defaults to `.`).
    pub dir: Option<PathBuf>,
    /// Local port to bind the workbench HTTP/WS server to.
    #[arg(long, default_value_t = 4173)]
    pub port: u16,
    /// Path to `@canopy-oss/plugin-sdk` for local TypeScript SDK resolution.
    #[arg(long, value_name = "PATH")]
    pub plugin_sdk: Option<PathBuf>,
    /// Optional directory containing `nsh.js` and `nsh.wasm` (overrides embedded/workspace web runtime).
    #[arg(long, value_name = "PATH")]
    pub web_assets: Option<PathBuf>,
    /// Initial plugin instance config as a JSON object or path to a JSON file.
    #[arg(long, value_name = "JSON_OR_FILE")]
    pub config: Option<String>,
    /// Optional JSON seed fixture pre-populating stored objects, children, or scenario on startup and reset.
    #[arg(long, value_name = "FILE")]
    pub seed: Option<PathBuf>,
    /// Local child plugin directory to bundle and hot-reload alongside the root plugin (repeatable).
    #[arg(long = "child", value_name = "DIR")]
    pub children: Vec<PathBuf>,
}

impl From<DevArgs> for DevRequest {
    fn from(args: DevArgs) -> Self {
        Self {
            dir: args.dir,
            port: args.port,
            plugin_sdk: args.plugin_sdk,
            web_assets: args.web_assets,
            config: args.config,
            seed: args.seed,
            children: args.children,
        }
    }
}

fn parse_json(raw: &str) -> Result<serde_json::Value, serde_json::Error> {
    serde_json::from_str(raw)
}

fn parse_json_object(raw: &str) -> Result<serde_json::Map<String, serde_json::Value>, String> {
    let value: serde_json::Value = serde_json::from_str(raw).map_err(|err| err.to_string())?;

    value
        .as_object()
        .cloned()
        .ok_or_else(|| "expected a JSON object".to_owned())
}

#[derive(Debug, Args)]
pub struct BuildArgs {
    /// Path to `package.json` or its containing directory.
    #[arg(long, value_name = "PATH")]
    pub manifest_path: Option<PathBuf>,
    /// Output directory (default: `<project>/dist`).
    #[arg(short, long, value_name = "DIRECTORY")]
    pub output: Option<PathBuf>,
}

impl From<BuildArgs> for BuildRequest {
    fn from(args: BuildArgs) -> Self {
        Self {
            manifest_path: args.manifest_path,
            output: args.output,
        }
    }
}

/// Errors returned when executing a CLI command.
#[derive(Debug, thiserror::Error)]
pub enum CliError {
    #[error(transparent)]
    Profiles(#[from] ProfileStoreError),
    #[error(transparent)]
    Login(#[from] LoginError),
    #[error("invalid CANOPY_CLI_ACCESS_TOKEN / --token: {0}")]
    InvalidToken(#[from] canopy_client::services::auth::InvalidAccessToken),
    #[error(transparent)]
    Resolve(#[from] CliClientError),
    #[error(transparent)]
    Client(#[from] ClientError),
    #[error(transparent)]
    PluginRpc(#[from] canopy_client::api_types::PluginStatus),
    #[error(transparent)]
    Build(#[from] PluginBuildError),
    #[error(transparent)]
    Add(#[from] PluginAddError),
    #[error(transparent)]
    Scaffold(#[from] PluginScaffoldError),
    #[error(transparent)]
    Dev(#[from] PluginDevError),
    #[error(transparent)]
    Tui(#[from] TuiError),
}

impl From<canopy_client::api::Error<canopy_client::api_types::ErrorResponse>> for CliError {
    fn from(err: canopy_client::api::Error<canopy_client::api_types::ErrorResponse>) -> Self {
        Self::Client(err.into())
    }
}

pub async fn run(
    cli: Cli,
    ctx: &CliContext,
    build_service: &PluginBuildService,
    add_service: &PluginAddService,
) -> Result<(), CliError> {
    let token = cli.token.map(AccessToken::try_from).transpose()?;
    let connect = || ctx.connect(cli.profile.as_ref(), cli.server.clone(), token.clone());

    match cli.command {
        Command::Profile {
            command: ProfileCommand::List,
        } => {
            for profile in ctx.profiles()? {
                println!("{}  {}", profile.name, profile.server.as_str());
            }
        }
        Command::Auth {
            command:
                AuthCommand::Login {
                    server,
                    tenant,
                    no_browser,
                    admin,
                },
        } => {
            let name = cli.profile.unwrap_or_default();

            ctx.login(
                &name,
                &server,
                AuthorizeOptions {
                    no_browser,
                    admin,
                    tenant,
                },
            )
            .await?;

            println!("Signed in to {}", server.as_str());
        }
        Command::Auth {
            command: AuthCommand::Logout,
        } => {
            let client = connect()?;

            client.logout().await?;

            println!("Signed out");
        }
        Command::Auth {
            command: AuthCommand::Status,
        }
        | Command::Whoami => {
            let client = connect()?;
            let profile = client.current_user().await?;

            match profile.email {
                Some(email) => println!("{} <{email}>", profile.display_name),
                None => println!("{} ({:?})", profile.display_name, profile.kind),
            }
        }
        Command::Group {
            command: GroupCommand::List,
        } => {
            let client = connect()?;

            for group in client.api().list_groups().await?.into_inner().groups {
                println!("{}  {}", group.id, group.name);
            }
        }
        Command::ServiceAccount { command } => {
            let client = connect()?;

            match command {
                ServiceAccountCommand::Create {
                    name,
                    description,
                    role,
                } => {
                    let body = CreateServiceAccountRequest {
                        display_name: name,
                        description,
                        role: role.into(),
                    };

                    let created = client
                        .api()
                        .create_service_account(&body)
                        .await?
                        .into_inner();

                    println!(
                        "{}",
                        serde_json::to_string_pretty(&created)
                            .expect("service account serializes to JSON")
                    );
                }
                ServiceAccountCommand::List => {
                    for account in client
                        .api()
                        .list_service_accounts()
                        .await?
                        .into_inner()
                        .service_accounts
                    {
                        println!(
                            "{}  {}  {:?}  {:?}",
                            account.id, account.display_name, account.role, account.status
                        );
                    }
                }
                ServiceAccountCommand::Get { id } => {
                    let account = client.api().get_service_account(&id).await?.into_inner();

                    println!(
                        "{}",
                        serde_json::to_string_pretty(&account)
                            .expect("service account serializes to JSON")
                    );
                }
                ServiceAccountCommand::Update {
                    id,
                    name,
                    description,
                    clear_description,
                    role,
                    status,
                } => {
                    let body = UpdateServiceAccountRequest {
                        display_name: name,
                        description,
                        clear_description: clear_description.then_some(true),
                        role: role.map(Into::into),
                        status: status.map(Into::into),
                    };

                    let updated = client
                        .api()
                        .update_service_account(&id, &body)
                        .await?
                        .into_inner();

                    println!(
                        "{}",
                        serde_json::to_string_pretty(&updated)
                            .expect("service account serializes to JSON")
                    );
                }
                ServiceAccountCommand::Delete { id } => {
                    client.api().delete_service_account(&id).await?;

                    println!("Deleted service account {id}");
                }
                ServiceAccountCommand::Token {
                    command:
                        ServiceAccountTokenCommand::Create {
                            service_account_id,
                            name,
                            scopes,
                            expires_at,
                        },
                } => {
                    let body = CreateApiTokenRequest {
                        name,
                        scopes: scopes.into_iter().map(String::from).collect(),
                        expires_at,
                    };

                    let created = client
                        .api()
                        .create_service_account_token(&service_account_id, &body)
                        .await?
                        .into_inner();

                    println!(
                        "{}",
                        serde_json::to_string_pretty(&created)
                            .expect("created token serializes to JSON")
                    );
                }
                ServiceAccountCommand::Token {
                    command: ServiceAccountTokenCommand::List { service_account_id },
                } => {
                    let tokens = client
                        .api()
                        .list_service_account_tokens(&service_account_id)
                        .await?
                        .into_inner()
                        .tokens;

                    println!(
                        "{}",
                        serde_json::to_string_pretty(&tokens)
                            .expect("token list serializes to JSON")
                    );
                }
                ServiceAccountCommand::Token {
                    command:
                        ServiceAccountTokenCommand::Revoke {
                            service_account_id,
                            token_id,
                        },
                } => {
                    client
                        .api()
                        .revoke_service_account_token(&service_account_id, &token_id)
                        .await?;

                    println!("Revoked token {token_id}");
                }
                ServiceAccountCommand::Webhook {
                    command:
                        ServiceAccountWebhookCommand::Create {
                            service_account_id,
                            name,
                            plugin_instance_id,
                            function,
                            expires_at,
                        },
                } => {
                    let body = CreateWebhookRequest {
                        name,
                        plugin_instance_id,
                        function,
                        expires_at,
                    };

                    let created = client
                        .api()
                        .create_service_account_webhook(&service_account_id, &body)
                        .await?
                        .into_inner();

                    println!(
                        "{}",
                        serde_json::to_string_pretty(&created)
                            .expect("created webhook serializes to JSON")
                    );
                }
                ServiceAccountCommand::Webhook {
                    command: ServiceAccountWebhookCommand::List { service_account_id },
                } => {
                    let webhooks = client
                        .api()
                        .list_service_account_webhooks(&service_account_id)
                        .await?
                        .into_inner()
                        .webhooks;

                    println!(
                        "{}",
                        serde_json::to_string_pretty(&webhooks)
                            .expect("webhook list serializes to JSON")
                    );
                }
                ServiceAccountCommand::Webhook {
                    command:
                        ServiceAccountWebhookCommand::Delete {
                            service_account_id,
                            webhook_id,
                        },
                } => {
                    client
                        .api()
                        .delete_service_account_webhook(&service_account_id, &webhook_id)
                        .await?;

                    println!("Deleted webhook {webhook_id}");
                }
            }
        }
        Command::Agent { command } => {
            let client = connect()?;

            match command {
                AgentCommand::Create {
                    name,
                    description,
                    system_prompt,
                    endpoint_url,
                    bearer_token,
                    headers,
                    command,
                    args,
                    env,
                    mcp_token_ttl_seconds,
                    role,
                } => {
                    let mcp_token_ttl_seconds =
                        mcp_token_ttl_seconds.map(|ttl| i64::try_from(ttl).unwrap_or(i64::MAX));

                    let transport = match (endpoint_url, command) {
                        (Some(endpoint_url), None) => AgentTransportRequest::AcpHttp {
                            endpoint_url,
                            bearer_token,
                            headers: headers.into_iter().map(Into::into).collect(),
                            mcp_token_ttl_seconds,
                        },
                        (None, Some(command)) => AgentTransportRequest::AcpStdio {
                            command,
                            args,
                            env: env.into_iter().map(Into::into).collect(),
                            mcp_token_ttl_seconds,
                        },
                        _ => unreachable!("clap enforces exactly one of endpoint_url or command"),
                    };

                    let body = CreateAgentRequest {
                        display_name: name,
                        description,
                        system_prompt,
                        role: role.into(),
                        transport,
                    };

                    let created = client.api().create_agent(&body).await?.into_inner();

                    println!(
                        "{}",
                        serde_json::to_string_pretty(&created).expect("agent serializes to JSON")
                    );
                }
                AgentCommand::List => {
                    for agent in client.api().list_agents().await?.into_inner().agents {
                        println!(
                            "{}  {}  {:?}  {:?}",
                            agent.id, agent.display_name, agent.role, agent.status
                        );
                    }
                }
                AgentCommand::Get { id } => {
                    let agent = client.api().get_agent(&id).await?.into_inner();

                    println!(
                        "{}",
                        serde_json::to_string_pretty(&agent).expect("agent serializes to JSON")
                    );
                }
                AgentCommand::Update {
                    id,
                    name,
                    description,
                    clear_description,
                    system_prompt,
                    clear_system_prompt,
                    endpoint_url,
                    bearer_token,
                    headers,
                    command,
                    args,
                    env,
                    mcp_token_ttl_seconds,
                    role,
                    status,
                } => {
                    let mcp_token_ttl_seconds =
                        mcp_token_ttl_seconds.map(|ttl| i64::try_from(ttl).unwrap_or(i64::MAX));

                    let transport = match (endpoint_url, command) {
                        (Some(endpoint_url), None) => Some(AgentTransportRequest::AcpHttp {
                            endpoint_url,
                            bearer_token,
                            headers: headers.into_iter().map(Into::into).collect(),
                            mcp_token_ttl_seconds,
                        }),
                        (None, Some(command)) => Some(AgentTransportRequest::AcpStdio {
                            command,
                            args,
                            env: env.into_iter().map(Into::into).collect(),
                            mcp_token_ttl_seconds,
                        }),
                        _ => None,
                    };

                    let body = UpdateAgentRequest {
                        display_name: name,
                        description,
                        clear_description: clear_description.then_some(true),
                        system_prompt,
                        clear_system_prompt: clear_system_prompt.then_some(true),
                        transport,
                        role: role.map(Into::into),
                        status: status.map(Into::into),
                    };

                    let updated = client.api().update_agent(&id, &body).await?.into_inner();

                    println!(
                        "{}",
                        serde_json::to_string_pretty(&updated).expect("agent serializes to JSON")
                    );
                }
                AgentCommand::Delete { id } => {
                    client.api().delete_agent(&id).await?;

                    println!("Deleted agent {id}");
                }
            }
        }
        Command::Plugin {
            command: PluginCommand::Discover,
        } => {
            let client = connect()?;
            let root = client
                .api()
                .client_bootstrap()
                .await?
                .into_inner()
                .root_plugin;

            println!("{}  {} {}", root.instance_id, root.name, root.version);
        }
        Command::Plugin {
            command: PluginCommand::Describe { instance_id },
        } => {
            let client = connect()?;
            let description = client
                .api()
                .describe_plugin(&instance_id)
                .await?
                .into_inner();

            println!(
                "{}",
                serde_json::to_string_pretty(&description)
                    .expect("described plugin serializes to JSON")
            );
        }
        Command::Plugin {
            command:
                PluginCommand::Invoke {
                    instance_id,
                    function,
                    data,
                },
        } => {
            let client = connect()?;
            let idempotency_key = canopy_client::IdempotencyKey::generate().into();
            let request = canopy_client::api_types::RpcRequest { function, data };

            let data = client
                .api()
                .invoke_plugin(&instance_id, &idempotency_key, &request)
                .await?
                .into_inner()
                .into_result()?;

            println!(
                "{}",
                serde_json::to_string_pretty(&data).expect("RPC response serializes to JSON")
            );
        }
        Command::Plugin {
            command: PluginCommand::Add { target },
        } => {
            let client = connect()?;
            let archive = add_service.pack_target(&target).await?;

            let installed = client.api().install_plugin(archive).await?.into_inner();

            println!(
                "Installed {}@{} ({})",
                installed.name, installed.version, installed.digest
            );
        }
        Command::Plugin {
            command: PluginCommand::List,
        } => {
            let client = connect()?;

            for plugin in client
                .api()
                .list_installed_plugins()
                .await?
                .into_inner()
                .plugins
            {
                let label = plugin.display_name.as_deref().unwrap_or("-");

                println!("{}@{}  {}", plugin.name, plugin.version, label);
            }
        }
        Command::Plugin {
            command: PluginCommand::Remove { name },
        } => {
            let client = connect()?;

            client.api().remove_installed_plugin(name.as_str()).await?;

            println!("Removed {name}");
        }
        Command::Plugin {
            command: PluginCommand::Enable { name },
        } => {
            let client = connect()?;

            let body = EnableDefaultPluginRequest {
                name: name.to_string(),
            };

            let enabled = client
                .api()
                .enable_default_plugin(&body)
                .await?
                .into_inner();

            println!(
                "Enabled {}@{} ({})",
                enabled.name, enabled.version, enabled.digest
            );
        }
        Command::Plugin {
            command: PluginCommand::SetRoot { name, config },
        } => {
            let client = connect()?;

            let body = SetRootPluginRequest {
                name: name.to_string(),
                config: config.unwrap_or_default(),
            };

            let root = client.api().set_root_plugin(&body).await?.into_inner();

            println!(
                "Set root plugin to {}@{} (instance {})",
                root.name, root.version, root.instance_id
            );
        }
        Command::Plugin {
            command: PluginCommand::New(args),
        } => {
            let request = ScaffoldRequest::from(args);
            let output = PluginScaffoldService::new().create(&request)?;

            println!(
                "Created plugin {}@{} in {}",
                output.name,
                output.version,
                output.dir.display()
            );
        }
        Command::Plugin {
            command: PluginCommand::Dev(args),
        } => {
            let request = DevRequest::from(args);

            run_dev_sandbox(&request).await?;
        }
        Command::Plugin {
            command: PluginCommand::Build(args),
        } => {
            let request = BuildRequest::from(args);
            let output = build_service.build(&request).await?;

            println!("Built {}", output.path);
        }
        Command::Tui => {
            let controller = ctx.host_controller(tokio::runtime::Handle::current());

            crate::tui::run_tui(controller).await?;
        }
    }

    Ok(())
}

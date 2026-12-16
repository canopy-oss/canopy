use std::path::PathBuf;

use canopy_plugin_registry::PluginName;
use clap::{Args, Parser, Subcommand};

use crate::{
    build::{BuildRequest, PluginBuildError, PluginBuildService, ProjectRequest},
    publish::{PluginPublishError, PluginPublishService, PublishReference, PublishRequest},
};

#[cfg(test)]
mod tests;

/// Top-level `canopy` command-line interface.
#[derive(Debug, Parser)]
#[command(name = "canopy", version, about = "Canopy workspace and plugin tools")]
pub struct Cli {
    /// Use a profile for this command.
    #[arg(long, global = true, env = "CANOPY_CLI_PROFILE")]
    pub profile: Option<crate::auth::ProfileName>,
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
    /// Manage tenant service accounts and their API tokens.
    ServiceAccount {
        #[command(subcommand)]
        command: ServiceAccountCommand,
    },
    Plugin {
        #[command(subcommand)]
        command: PluginCommand,
    },
}

#[derive(Debug, Subcommand)]
pub enum ProfileCommand {
    /// Show saved profiles and mark the active one.
    List,
    /// Set the active profile.
    Use { name: crate::auth::ProfileName },
}

#[derive(Debug, Subcommand)]
pub enum GroupCommand {
    /// List groups in the current workspace.
    List,
}

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
pub enum ServiceAccountRoleArg {
    Member,
    Admin,
}

impl From<ServiceAccountRoleArg> for canopy_api_client::types::ServiceAccountRoleWire {
    fn from(value: ServiceAccountRoleArg) -> Self {
        match value {
            ServiceAccountRoleArg::Member => Self::Member,
            ServiceAccountRoleArg::Admin => Self::Admin,
        }
    }
}

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
pub enum ServiceAccountStatusArg {
    Active,
    Inactive,
}

impl From<ServiceAccountStatusArg> for canopy_api_client::types::ServiceAccountStatusWire {
    fn from(value: ServiceAccountStatusArg) -> Self {
        match value {
            ServiceAccountStatusArg::Active => Self::Active,
            ServiceAccountStatusArg::Inactive => Self::Inactive,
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
        role: ServiceAccountRoleArg,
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
        role: Option<ServiceAccountRoleArg>,
        #[arg(long, value_enum)]
        status: Option<ServiceAccountStatusArg>,
    },
    /// Delete a service account and revoke its API tokens.
    Delete { id: uuid::Uuid },
    /// Manage API tokens for a service account.
    Token {
        #[command(subcommand)]
        command: ServiceAccountTokenCommand,
    },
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
pub enum AuthCommand {
    /// Sign in through your browser.
    Login {
        #[arg(long)]
        server: crate::auth::ServerOrigin,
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
    /// Build browser assets and an async server component into a plugin directory.
    Build(BuildArgs),
    /// Publish a built plugin directory to an OCI registry.
    Push(PushArgs),
}

fn parse_json(raw: &str) -> Result<serde_json::Value, serde_json::Error> {
    serde_json::from_str(raw)
}

#[derive(Debug, Args)]
pub struct BuildArgs {
    #[arg(long, value_name = "PATH")]
    pub manifest_path: Option<PathBuf>,
    #[arg(short, long, value_name = "NAME")]
    pub package: Option<String>,
    #[arg(long, value_name = "NAME")]
    pub bin: Option<String>,
    /// Plugin identity, such as canopy/hello_world.
    #[arg(long)]
    pub name: PluginName,
    /// New output directory (default: <target>/<package>-<version>.plugin).
    #[arg(short, long, value_name = "DIRECTORY")]
    pub output: Option<PathBuf>,
}

impl From<BuildArgs> for BuildRequest {
    fn from(args: BuildArgs) -> Self {
        Self {
            project: ProjectRequest {
                manifest_path: args.manifest_path,
                package: args.package,
                bin: args.bin,
            },
            name: args.name,
            output: args.output,
        }
    }
}

#[derive(Debug, Args)]
pub struct PushArgs {
    pub directory: PathBuf,
    pub reference: PublishReference,
    /// Use HTTP for an explicitly selected development registry.
    #[arg(long)]
    pub plain_http: bool,
}

impl From<PushArgs> for PublishRequest {
    fn from(args: PushArgs) -> Self {
        Self {
            directory: args.directory,
            reference: args.reference,
            plain_http: args.plain_http,
        }
    }
}

/// Errors returned when executing a CLI command.
#[derive(Debug, thiserror::Error)]
pub enum CliError {
    #[error(transparent)]
    Auth(#[from] crate::auth::AuthError),
    #[error(transparent)]
    Api(Box<canopy_api_client::Error<canopy_api_client::types::ErrorResponse>>),
    #[error("plugin RPC error ({code:?}): {message}")]
    PluginRpc {
        code: canopy_protocol::rpc::RpcCode,
        message: String,
    },
    #[error(transparent)]
    Build(#[from] PluginBuildError),
    #[error(transparent)]
    Publish(#[from] PluginPublishError),
}

impl From<canopy_api_client::Error<canopy_api_client::types::ErrorResponse>> for CliError {
    fn from(value: canopy_api_client::Error<canopy_api_client::types::ErrorResponse>) -> Self {
        Self::Api(Box::new(value))
    }
}

pub async fn run(
    cli: Cli,
    auth: &crate::auth::AuthService,
    build_service: &PluginBuildService,
    publish_service: &PluginPublishService,
) -> Result<(), CliError> {
    match cli.command {
        Command::Profile {
            command: ProfileCommand::Use { name },
        } => {
            auth.select(name)?;
        }
        Command::Profile {
            command: ProfileCommand::List,
        } => {
            let config = auth.profiles()?;

            for (name, profile) in config.profiles {
                let marker = if name == config.active_profile {
                    "*"
                } else {
                    " "
                };

                println!("{marker} {name}  {}", profile.server.as_str());
            }
        }
        Command::Auth {
            command:
                AuthCommand::Login {
                    server,
                    no_browser,
                    admin,
                },
        } => {
            auth.login(cli.profile, &server, no_browser, admin).await?;

            println!("Signed in to {}", server.as_str());
        }
        Command::Auth {
            command: AuthCommand::Logout,
        } => {
            auth.logout(cli.profile.as_ref()).await?;

            println!("Signed out");
        }
        Command::Auth {
            command: AuthCommand::Status,
        }
        | Command::Whoami => {
            let client = auth.api_client(cli.profile.as_ref()).await?;

            let profile = client.me().await?.into_inner();

            match profile.email {
                Some(email) => println!("{} <{email}>", profile.display_name),
                None => println!("{} ({:?})", profile.display_name, profile.kind),
            }
        }
        Command::Group {
            command: GroupCommand::List,
        } => {
            let client = auth.api_client(cli.profile.as_ref()).await?;

            let groups = client.list_groups().await?.into_inner();

            for group in groups.groups {
                println!("{}  {}", group.id, group.name);
            }
        }
        Command::ServiceAccount { command } => {
            let client = auth.api_client(cli.profile.as_ref()).await?;

            match command {
                ServiceAccountCommand::Create {
                    name,
                    description,
                    role,
                } => {
                    let body = canopy_api_client::types::CreateServiceAccountRequest {
                        display_name: name,
                        description,
                        role: role.into(),
                    };

                    let created = client.create_service_account(&body).await?.into_inner();

                    println!(
                        "{}",
                        serde_json::to_string_pretty(&created)
                            .expect("service account serializes to JSON")
                    );
                }
                ServiceAccountCommand::List => {
                    let list = client.list_service_accounts().await?.into_inner();

                    for account in list.service_accounts {
                        println!(
                            "{}  {}  {:?}  {:?}",
                            account.id, account.display_name, account.role, account.status
                        );
                    }
                }
                ServiceAccountCommand::Get { id } => {
                    let account = client.get_service_account(&id).await?.into_inner();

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
                    let body = canopy_api_client::types::UpdateServiceAccountRequest {
                        display_name: name,
                        description,
                        clear_description: Some(clear_description),
                        role: role.map(Into::into),
                        status: status.map(Into::into),
                    };

                    let updated = client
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
                    client.delete_service_account(&id).await?;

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
                    let body = canopy_api_client::types::CreateApiTokenRequest {
                        name,
                        scopes: scopes.into_iter().map(String::from).collect(),
                        expires_at,
                    };

                    let created = client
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
                    let list = client
                        .list_service_account_tokens(&service_account_id)
                        .await?
                        .into_inner();

                    println!(
                        "{}",
                        serde_json::to_string_pretty(&list).expect("token list serializes to JSON")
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
                        .revoke_service_account_token(&service_account_id, &token_id)
                        .await?;

                    println!("Revoked token {token_id}");
                }
            }
        }
        Command::Plugin {
            command: PluginCommand::Discover,
        } => {
            let client = auth.api_client(cli.profile.as_ref()).await?;

            let bootstrap = client.client_bootstrap().await?.into_inner();

            println!(
                "{}  {} {}",
                bootstrap.root_plugin.instance_id,
                bootstrap.root_plugin.name,
                bootstrap.root_plugin.version,
            );
        }
        Command::Plugin {
            command: PluginCommand::Describe { instance_id },
        } => {
            let client = auth.api_client(cli.profile.as_ref()).await?;

            let description = client.describe_plugin(&instance_id).await?.into_inner();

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
            let client = auth.api_client(cli.profile.as_ref()).await?;

            let request = canopy_api_client::types::RpcRequest {
                request_id: uuid::Uuid::new_v4(),
                function,
                data,
            };

            let response = client.invoke_plugin(&instance_id, &request).await?;

            let rpc_status = response
                .headers()
                .get(canopy_protocol::rpc::RPC_STATUS_HEADER)
                .and_then(|value| value.to_str().ok())
                .and_then(|raw| raw.parse::<u8>().ok())
                .and_then(|code| canopy_protocol::rpc::RpcCode::try_from(code).ok());

            if let Some(code) = rpc_status
                && code != canopy_protocol::rpc::RpcCode::Ok
            {
                let message = response
                    .headers()
                    .get(canopy_protocol::rpc::RPC_MESSAGE_HEADER)
                    .and_then(|value| value.to_str().ok())
                    .unwrap_or("plugin RPC failed")
                    .to_owned();

                return Err(CliError::PluginRpc { code, message });
            }

            let result = response.into_inner();

            println!(
                "{}",
                serde_json::to_string_pretty(&result).expect("RPC response serializes to JSON")
            );
        }
        Command::Plugin {
            command: PluginCommand::Build(args),
        } => {
            let request = BuildRequest::from(args);
            let output = build_service.build(&request)?;

            println!("Built {}", output.path);
        }
        Command::Plugin {
            command: PluginCommand::Push(args),
        } => {
            let request = PublishRequest::from(args);

            publish_service.publish(&request).await?;

            println!("Published {}", request.reference);
        }
    }

    Ok(())
}

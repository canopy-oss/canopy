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

#[derive(Debug, Subcommand)]
pub enum AuthCommand {
    /// Sign in through your browser.
    Login {
        #[arg(long)]
        server: crate::auth::ServerOrigin,
        /// Print the sign-in URL instead of opening the browser.
        #[arg(long)]
        no_browser: bool,
    },
    /// Verify the saved login against the server.
    Status,
    /// Revoke the current CLI credentials.
    Logout,
}

#[derive(Debug, Subcommand)]
pub enum PluginCommand {
    /// Build browser assets and an async server component into a plugin directory.
    Build(BuildArgs),
    /// Publish a built plugin directory to an OCI registry.
    Push(PushArgs),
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
            command: AuthCommand::Login { server, no_browser },
        } => {
            auth.login(cli.profile, &server, no_browser).await?;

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

            println!("{} <{}>", profile.display_name, profile.email,);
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

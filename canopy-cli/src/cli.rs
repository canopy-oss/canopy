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
#[command(name = "canopy", version, about = "Canopy plugin tools")]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    Plugin {
        #[command(subcommand)]
        command: PluginCommand,
    },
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
    Build(#[from] PluginBuildError),
    #[error(transparent)]
    Publish(#[from] PluginPublishError),
}

pub async fn run(
    cli: Cli,
    build_service: &PluginBuildService,
    publish_service: &PluginPublishService,
) -> Result<(), CliError> {
    match cli.command {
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

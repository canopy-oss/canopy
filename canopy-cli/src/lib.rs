mod build;
mod package;
mod paths;
mod publish;

use anyhow::Result;
use clap::{Args, Parser, Subcommand};
use std::path::PathBuf;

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
#[derive(Debug, Default, Args)]
pub struct BuildArgs {
    #[arg(long, value_name = "PATH")]
    pub manifest_path: Option<PathBuf>,
    #[arg(short, long, value_name = "NAME")]
    pub package: Option<String>,
    #[arg(long, value_name = "NAME")]
    pub bin: Option<String>,
    /// Plugin identity, such as canopy/hello_world.
    #[arg(long)]
    pub name: String,
    /// New output directory (default: <target>/<package>-<version>.plugin).
    #[arg(short, long, value_name = "DIRECTORY")]
    pub output: Option<PathBuf>,
}
#[derive(Debug, Args)]
pub struct PushArgs {
    pub directory: PathBuf,
    pub reference: String,
    /// Use HTTP for an explicitly selected development registry.
    #[arg(long)]
    pub plain_http: bool,
}
pub async fn run(cli: Cli) -> Result<()> {
    match cli.command {
        Command::Plugin {
            command: PluginCommand::Build(args),
        } => {
            let path = build::build(&args)?;
            println!("Built {}", path.display());
        }
        Command::Plugin {
            command: PluginCommand::Push(args),
        } => {
            publish::push(&args.directory, &args.reference, args.plain_http).await?;

            let reference = &args.reference;
            println!("Published {reference}");
        }
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cli_contract() {
        assert!(
            Cli::try_parse_from(["canopy", "plugin", "build", "--base-path", "/custom"]).is_err()
        );

        assert!(
            Cli::try_parse_from([
                "canopy",
                "plugin",
                "push",
                "demo.plugin",
                "localhost:5000/test/demo:1.0",
                "--plain-http"
            ])
            .is_ok()
        );

        assert!(
            Cli::try_parse_from([
                "canopy",
                "plugin",
                "build",
                "--name",
                "test/demo",
                "-p",
                "demo",
                "-o",
                "demo.plugin"
            ])
            .is_ok()
        );
    }
}

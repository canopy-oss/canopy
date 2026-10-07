mod build;
mod package;
mod paths;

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
    /// Build a release Dioxus browser app into an OCI Image Layout directory.
    Build(BuildArgs),
    /// Publish an OCI plugin layout to a registry.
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
    /// New layout directory (default: <target>/<name>-<version>.oci).
    #[arg(short, long, value_name = "DIRECTORY")]
    pub output: Option<PathBuf>,
}
#[derive(Debug, Args)]
pub struct PushArgs {
    pub layout: PathBuf,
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
            let reference = canopy_plugin_package::registry::push(
                &args.layout,
                &args.reference,
                args.plain_http,
            )
            .await?;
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
                "demo.oci",
                "localhost:5000/demo:1.0",
                "--plain-http"
            ])
            .is_ok()
        );
        assert!(
            Cli::try_parse_from(["canopy", "plugin", "build", "-p", "demo", "-o", "demo.oci"])
                .is_ok()
        );
    }
}

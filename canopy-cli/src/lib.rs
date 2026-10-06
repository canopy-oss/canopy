mod build;
mod package;
mod paths;

use std::path::PathBuf;

use anyhow::Result;
use clap::{Args, Parser, Subcommand};

#[derive(Debug, Parser)]
#[command(name = "canopy", version, about = "Canopy plugin tools")]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Build and package browser plugins.
    Plugin {
        #[command(subcommand)]
        command: PluginCommand,
    },
}

#[derive(Debug, Subcommand)]
pub enum PluginCommand {
    /// Build a release Dioxus browser app into a .canopy ZIP archive.
    Build(BuildArgs),
}

#[derive(Debug, Default, Args)]
pub struct BuildArgs {
    /// Cargo manifest to build (defaults to the current Cargo project).
    #[arg(long, value_name = "PATH")]
    pub manifest_path: Option<PathBuf>,
    /// Workspace package to build; required when selection is ambiguous.
    #[arg(short, long, value_name = "NAME")]
    pub package: Option<String>,
    /// Binary target to build; required when the package has multiple binaries.
    #[arg(long, value_name = "NAME")]
    pub bin: Option<String>,
    /// Archive filename (defaults to <target>/<name>-<version>.canopy).
    #[arg(short, long, value_name = "FILE")]
    pub output: Option<PathBuf>,
    /// Asset URL prefix (defaults to /plugins/<name>/<version>/files).
    #[arg(long, value_name = "URL_PATH")]
    pub base_path: Option<String>,
}

pub fn run(cli: Cli) -> Result<()> {
    match cli.command {
        Command::Plugin {
            command: PluginCommand::Build(args),
        } => {
            let path = build::build(&args)?;
            println!("Built {}", path.display());
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_build_options() {
        let cli = Cli::try_parse_from([
            "canopy",
            "plugin",
            "build",
            "--manifest-path",
            "app/Cargo.toml",
            "-p",
            "my-plugin",
            "--bin",
            "ui",
            "-o",
            "out.canopy",
            "--base-path",
            "/custom/files",
        ])
        .unwrap();
        let Command::Plugin {
            command: PluginCommand::Build(args),
        } = cli.command;
        assert_eq!(args.manifest_path, Some("app/Cargo.toml".into()));
        assert_eq!(args.package.as_deref(), Some("my-plugin"));
        assert_eq!(args.bin.as_deref(), Some("ui"));
        assert_eq!(args.output, Some("out.canopy".into()));
        assert_eq!(args.base_path.as_deref(), Some("/custom/files"));
    }

    #[test]
    fn new_is_not_exposed() {
        assert!(Cli::try_parse_from(["canopy", "plugin", "new", "demo"]).is_err());
    }
}

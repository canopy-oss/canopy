use std::path::{Component, Path, PathBuf};

use async_trait::async_trait;
use serde::Deserialize;
use tokio::process::Command;

use super::{NpmPackError, NpmPacker};

/// [`NpmPacker`] implementation invoking the `npm` CLI binary.
#[derive(Default)]
pub struct CliNpmPacker;

impl CliNpmPacker {
    pub fn new() -> Self {
        Self
    }
}

#[derive(Deserialize)]
struct NpmPackJsonEntry {
    filename: String,
}

#[async_trait]
impl NpmPacker for CliNpmPacker {
    async fn pack(&self, target: &str, dest_dir: &Path) -> Result<PathBuf, NpmPackError> {
        let mut command = Command::new("npm");

        command
            .arg("pack")
            .arg("--pack-destination")
            .arg(dest_dir)
            .arg("--json")
            .arg("--ignore-scripts")
            .arg("--")
            .arg(target);

        let output = command.output().await.map_err(|error| {
            NpmPackError::Command(anyhow::anyhow!("failed to spawn `npm pack`: {error}"))
        })?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let stdout = String::from_utf8_lossy(&output.stdout);

            return Err(NpmPackError::Command(anyhow::anyhow!(
                "npm pack exited with {}: {}{}",
                output.status,
                stderr.trim(),
                if stdout.trim().is_empty() {
                    String::new()
                } else {
                    format!("\n{}", stdout.trim())
                }
            )));
        }

        let entries: Vec<NpmPackJsonEntry> =
            serde_json::from_slice(&output.stdout).map_err(|error| {
                NpmPackError::Command(anyhow::anyhow!(
                    "failed to parse `npm pack --json` output: {error}"
                ))
            })?;

        let filename = entries
            .into_iter()
            .last()
            .map(|entry| entry.filename)
            .ok_or_else(|| {
                NpmPackError::Command(anyhow::anyhow!("`npm pack --json` produced no archive"))
            })?;

        let mut components = Path::new(&filename).components();

        match (components.next(), components.next()) {
            (Some(Component::Normal(_)), None) => Ok(dest_dir.join(&filename)),
            _ => Err(NpmPackError::Command(anyhow::anyhow!(
                "`npm pack --json` returned an invalid archive filename: {filename}"
            ))),
        }
    }
}

use std::sync::Arc;

use canopy_cli::{
    Cli,
    auth::{
        AuthService, CredentialStore, config::FileProfiles, file_credentials::FileCredentials,
        keyring::SystemCredentials, oauth::NativeOAuth,
    },
    build::{DioxusCargoBuildEngine, PluginBuildService, StdoutBuildProgress},
    package::FsPluginPackageStore,
    publish::{OciPublisherFactory, PluginPublishService},
};
use clap::Parser;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let packages = Arc::new(FsPluginPackageStore::new());
    let engine = Arc::new(DioxusCargoBuildEngine::new());
    let progress = Arc::new(StdoutBuildProgress::new());
    let publishers = Arc::new(OciPublisherFactory::new());

    let build_service = PluginBuildService::new(engine, Arc::clone(&packages) as _, progress);
    let publish_service = PluginPublishService::new(packages, publishers);

    let credentials: Arc<dyn CredentialStore> = match std::env::var("CANOPY_CLI_CREDENTIAL_STORE") {
        Ok(value) if value == "keyring" => Arc::new(SystemCredentials),
        Ok(value) if value == "file" => Arc::new(FileCredentials::default()),
        Err(std::env::VarError::NotPresent) => Arc::new(FileCredentials::default()),
        Ok(other) => anyhow::bail!(
            "unsupported CANOPY_CLI_CREDENTIAL_STORE value '{other}' (expected 'file' or 'keyring')"
        ),
        Err(_) => anyhow::bail!("invalid CANOPY_CLI_CREDENTIAL_STORE"),
    };

    let auth = AuthService::new(
        Arc::new(FileProfiles::default()),
        credentials,
        Arc::new(NativeOAuth),
    );

    canopy_cli::run(Cli::parse(), &auth, &build_service, &publish_service).await?;

    Ok(())
}

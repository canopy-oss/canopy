use std::{path::PathBuf, sync::Arc};

use canopy_client::{ProfileStore, services::profiles::file::FileProfileStore};
use canopy_host_nsh::HostController;

#[cfg(target_os = "android")]
pub mod android;
#[cfg(target_os = "ios")]
pub mod ios;
#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(target_os = "macos")]
pub mod macos;
#[cfg(target_os = "windows")]
pub mod windows;

#[cfg(target_os = "android")]
use android as platform;
#[cfg(target_os = "ios")]
use ios as platform;
#[cfg(target_os = "linux")]
use linux as platform;
#[cfg(target_os = "macos")]
use macos as platform;
#[cfg(target_os = "windows")]
use windows as platform;

/// Reverse-DNS application identifier and OS keyring service name.
pub const APP_ID: &str = "io.github.canopy-oss.app";

fn default_app_data_dir() -> PathBuf {
    std::env::var_os("CANOPY_APP_DATA_DIR")
        .map(PathBuf::from)
        .or_else(|| dirs::data_local_dir().map(|path| path.join(APP_ID)))
        .unwrap_or_else(|| PathBuf::from(".canopy-app"))
}

/// Builds a [`HostController`] wired with the active platform's storage and OAuth adapters.
pub fn build_controller(runtime: tokio::runtime::Handle) -> anyhow::Result<Arc<HostController>> {
    let data_dir = default_app_data_dir();
    let profiles: Arc<dyn ProfileStore> = Arc::new(FileProfileStore::new(Some(data_dir.clone())));
    let credentials = platform::credential_store(&data_dir);
    let oauth = platform::oauth_client()?;

    Ok(HostController::new(runtime, profiles, credentials, oauth))
}

/// Launches the Canopy native host on desktop and iOS platforms.
#[cfg(not(target_os = "android"))]
pub fn run() -> anyhow::Result<()> {
    let data_dir = default_app_data_dir();

    let mut log_options = nsh_engine::logging::LogOptions::default();
    log_options.development = cfg!(debug_assertions);
    log_options.directory = Some(data_dir.join("logs"));
    log_options.output = Some(Box::new(|record| {
        eprintln!(
            "[{}] {}: {}",
            record.level(),
            record.target(),
            record.args()
        );
    }));
    nsh_engine::logging::install(log_options);

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;

    let controller = build_controller(runtime.handle().clone())?;

    platform::run(controller)
}

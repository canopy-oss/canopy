mod app;
pub use app::{CanopyHost, PluginView};

#[cfg(feature = "web")]
mod bootstrap;
#[cfg(feature = "web")]
pub use bootstrap::launch;

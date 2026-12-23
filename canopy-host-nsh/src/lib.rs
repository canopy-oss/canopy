//! Cross-platform NSH shell frontend bundle and multi-profile host runtime shared by Canopy native, TUI, and web hosts.

pub mod capability;
#[cfg(not(target_arch = "wasm32"))]
pub mod channel;
#[cfg(not(target_arch = "wasm32"))]
pub mod controller;
pub mod core;
pub mod shell_state;
pub mod theme;
#[cfg(target_arch = "wasm32")]
pub mod web;

pub use canopy_plugin::host::PLUGIN_SURFACE_COMPONENT;
pub use capability::{DEFAULT_PLUGIN_CAPABILITIES, SHELL_CAPABILITIES, capabilities_json};
#[cfg(not(target_arch = "wasm32"))]
pub use channel::{
    PluginEventHandle, SurfaceRegistrar, build_plugin_bundle, configure_host_channel,
};
#[cfg(not(target_arch = "wasm32"))]
pub use controller::{HostController, PreparedSurface};
pub use core::{
    ConnectedProfile, ConsentPrompt, HostCore, MountedPluginMeta, ProfileSession,
    ProfileSessionState, SurfaceEntry,
};
pub use shell_state::{
    ShellMode, ShellProfileStatus, ShellProfileSummary, ShellState, ShellThemeOption,
    ShellUserSummary,
};
pub use theme::{
    DEFAULT_FONT_SIZE, HOST_THEMES, HostThemePreset, MAX_FONT_SIZE, MIN_FONT_SIZE,
    ThemeAppearanceMode, ThemeDensity, ThemeId, ThemeRadius, ThemeSettings, UnknownThemeError,
    clamp_font_size,
};

/// Compiled NSH shell frontend bundle.
pub const SHELL_JS: &str = include_str!(concat!(env!("OUT_DIR"), "/shell.js"));

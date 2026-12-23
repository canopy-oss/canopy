use serde::{Deserialize, Serialize};

use super::{ThemeAppearanceMode, ThemeDensity, ThemeId, ThemeRadius, ThemeSettings};

/// Active presentation mode of the first-party Canopy shell frontend.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ShellMode {
    Loading,
    Login,
    Consent,
    Ready,
}

/// Connection state of a saved profile displayed in the shell rail.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ShellProfileStatus {
    Loading,
    Ready,
    SignedOut,
}

/// Summary of one saved profile rendered in the shell's left-hand profile rail.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShellProfileSummary {
    pub name: String,
    pub server: String,
    pub label: String,
    pub status: ShellProfileStatus,
}

/// Signed-in user summary for the currently selected profile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShellUserSummary {
    pub id: String,
    pub display_name: String,
    pub email: Option<String>,
    pub photo_url: Option<String>,
}

/// Metadata for a host theme preset rendered in the Settings theme picker.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShellThemeOption {
    pub id: String,
    pub name: String,
    pub swatch: String,
    pub light_bg: String,
    pub dark_bg: String,
}

impl From<ThemeId> for ShellThemeOption {
    fn from(id: ThemeId) -> Self {
        let preset = id.preset();

        Self {
            id: id.slug().to_owned(),
            name: preset.name.to_owned(),
            swatch: preset.swatch.to_owned(),
            light_bg: preset.light_bg.to_owned(),
            dark_bg: preset.dark_bg.to_owned(),
        }
    }
}

/// Wire state pushed by Canopy hosts to `canopy.shell.state`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShellState {
    pub mode: ShellMode,
    pub theme_name: String,
    pub theme_id: String,
    pub theme_appearance: ThemeAppearanceMode,
    pub theme_density: ThemeDensity,
    pub theme_radius: ThemeRadius,
    pub theme_font_size: u16,
    pub themes: Vec<ShellThemeOption>,
    pub current_user: Option<ShellUserSummary>,
    pub error: Option<String>,
    #[serde(default)]
    pub fixed_server: bool,
    #[serde(default)]
    pub profiles: Vec<ShellProfileSummary>,
    #[serde(default)]
    pub selected_profile: Option<String>,
    #[serde(default)]
    pub root_surface_id: Option<String>,
    #[serde(default)]
    pub rail_hidden: bool,
    #[serde(default)]
    pub consent_client: Option<String>,
    #[serde(default)]
    pub consent_client_host: Option<String>,
    #[serde(default)]
    pub consent_redirect_host: Option<String>,
    #[serde(default)]
    pub consent_redirect_is_loopback: bool,
    #[serde(default)]
    pub consent_tenant_slug: Option<String>,
    #[serde(default)]
    pub consent_user_display_name: Option<String>,
    #[serde(default)]
    pub consent_user_email: Option<String>,
    #[serde(default)]
    pub consent_scopes: Vec<String>,
}

impl ShellState {
    pub fn new(mode: ShellMode, settings: ThemeSettings) -> Self {
        Self {
            mode,
            theme_name: settings.theme.display_name().to_owned(),
            theme_id: settings.theme.slug().to_owned(),
            theme_appearance: settings.appearance,
            theme_density: settings.density,
            theme_radius: settings.radius,
            theme_font_size: settings.font_size,
            themes: ThemeId::ALL
                .iter()
                .copied()
                .map(ShellThemeOption::from)
                .collect(),
            current_user: None,
            error: None,
            fixed_server: false,
            profiles: Vec::new(),
            selected_profile: None,
            root_surface_id: None,
            rail_hidden: false,
            consent_client: None,
            consent_client_host: None,
            consent_redirect_host: None,
            consent_redirect_is_loopback: false,
            consent_tenant_slug: None,
            consent_user_display_name: None,
            consent_user_email: None,
            consent_scopes: Vec::new(),
        }
    }
}

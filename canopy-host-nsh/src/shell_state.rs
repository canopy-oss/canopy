use serde::{Deserialize, Serialize};

use super::ThemeId;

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

/// Wire state pushed by Canopy hosts to `canopy.shell.state`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShellState {
    pub mode: ShellMode,
    pub theme_name: String,
    pub themes: Vec<String>,
    pub user_label: String,
    pub error: Option<String>,
    #[serde(default)]
    pub fixed_server: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub profiles: Vec<ShellProfileSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_profile: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_surface_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub consent_client: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub consent_scopes: Vec<String>,
}

impl ShellState {
    pub fn new(mode: ShellMode, theme: ThemeId, user_label: impl Into<String>) -> Self {
        Self {
            mode,
            theme_name: theme.display_name().to_owned(),
            themes: ThemeId::ALL
                .iter()
                .map(|id| id.display_name().to_owned())
                .collect(),
            user_label: user_label.into(),
            error: None,
            fixed_server: false,
            profiles: Vec::new(),
            selected_profile: None,
            root_surface_id: None,
            consent_client: None,
            consent_scopes: Vec::new(),
        }
    }
}

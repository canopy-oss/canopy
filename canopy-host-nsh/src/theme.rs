use std::{fmt, str::FromStr};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

const GREEN_THEME_JSON: &str = include_str!("../themes/green.json");
const VIOLET_THEME_JSON: &str = include_str!("../themes/violet.json");
const INDIGO_THEME_JSON: &str = include_str!("../themes/indigo.json");
const BLUE_THEME_JSON: &str = include_str!("../themes/blue.json");
const AMBER_THEME_JSON: &str = include_str!("../themes/amber.json");
const ROSE_THEME_JSON: &str = include_str!("../themes/rose.json");
const COMPACT_DENSITY_JSON: &str = include_str!("../themes/compact.json");

/// Minimum user-selectable base font size in points.
pub const MIN_FONT_SIZE: u16 = 12;

/// Default base font size in points (matches system / Tailwind `text-base`).
pub const DEFAULT_FONT_SIZE: u16 = 16;

/// Maximum user-selectable base font size in points.
pub const MAX_FONT_SIZE: u16 = 20;

/// Identifier for an official `nsh-longbridge` color preset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeId {
    #[default]
    Neutral,
    Green,
    Violet,
    Indigo,
    Blue,
    Amber,
    Rose,
}

/// Appearance mode controlling whether light, dark, or system colors are used.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeAppearanceMode {
    #[default]
    System,
    Light,
    Dark,
}

/// Global control density preset applied across shell and plugin components.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeDensity {
    #[default]
    Default,
    Compact,
}

/// Global corner radius preset applied across shell and plugin components.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeRadius {
    Sharp,
    #[default]
    Default,
    Rounded,
}

fn default_font_size() -> u16 {
    DEFAULT_FONT_SIZE
}

/// Active host look-and-feel settings inherited by all mounted Canopy plugins.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThemeSettings {
    #[serde(default)]
    pub theme: ThemeId,
    #[serde(default)]
    pub appearance: ThemeAppearanceMode,
    #[serde(default)]
    pub density: ThemeDensity,
    #[serde(default)]
    pub radius: ThemeRadius,
    #[serde(default = "default_font_size")]
    pub font_size: u16,
}

impl Default for ThemeSettings {
    fn default() -> Self {
        Self {
            theme: ThemeId::default(),
            appearance: ThemeAppearanceMode::default(),
            density: ThemeDensity::default(),
            radius: ThemeRadius::default(),
            font_size: DEFAULT_FONT_SIZE,
        }
    }
}

/// Errors returned when parsing a theme setting string.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("unknown host theme setting '{0}'")]
pub struct UnknownThemeError(String);

impl ThemeId {
    pub const ALL: &[Self] = &[
        Self::Neutral,
        Self::Green,
        Self::Violet,
        Self::Indigo,
        Self::Blue,
        Self::Amber,
        Self::Rose,
    ];

    pub fn preset(self) -> HostThemePreset {
        HostThemePreset::from(self)
    }

    pub fn slug(self) -> &'static str {
        match self {
            Self::Neutral => "neutral",
            Self::Green => "green",
            Self::Violet => "violet",
            Self::Indigo => "indigo",
            Self::Blue => "blue",
            Self::Amber => "amber",
            Self::Rose => "rose",
        }
    }

    pub fn display_name(self) -> &'static str {
        self.preset().name
    }
}

impl From<ThemeId> for HostThemePreset {
    fn from(id: ThemeId) -> Self {
        match id {
            ThemeId::Neutral => HOST_THEMES[0],
            ThemeId::Green => HOST_THEMES[1],
            ThemeId::Violet => HOST_THEMES[2],
            ThemeId::Indigo => HOST_THEMES[3],
            ThemeId::Blue => HOST_THEMES[4],
            ThemeId::Amber => HOST_THEMES[5],
            ThemeId::Rose => HOST_THEMES[6],
        }
    }
}

impl FromStr for ThemeId {
    type Err = UnknownThemeError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.trim().to_ascii_lowercase().as_str() {
            "neutral" | "zinc" | "paper" | "canopy paper" => Ok(Self::Neutral),
            "green" | "forest" | "canopy forest" | "longbridge" => Ok(Self::Green),
            "violet" => Ok(Self::Violet),
            "indigo" => Ok(Self::Indigo),
            "blue" | "ocean" | "midnight" | "canopy midnight" => Ok(Self::Blue),
            "amber" | "gold" => Ok(Self::Amber),
            "rose" | "crimson" => Ok(Self::Rose),
            other => Err(UnknownThemeError(other.to_owned())),
        }
    }
}

impl fmt::Display for ThemeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.display_name())
    }
}

impl FromStr for ThemeAppearanceMode {
    type Err = UnknownThemeError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.trim().to_ascii_lowercase().as_str() {
            "system" => Ok(Self::System),
            "light" => Ok(Self::Light),
            "dark" => Ok(Self::Dark),
            other => Err(UnknownThemeError(other.to_owned())),
        }
    }
}

impl FromStr for ThemeDensity {
    type Err = UnknownThemeError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.trim().to_ascii_lowercase().as_str() {
            "default" => Ok(Self::Default),
            "compact" => Ok(Self::Compact),
            other => Err(UnknownThemeError(other.to_owned())),
        }
    }
}

impl FromStr for ThemeRadius {
    type Err = UnknownThemeError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.trim().to_ascii_lowercase().as_str() {
            "sharp" => Ok(Self::Sharp),
            "default" => Ok(Self::Default),
            "rounded" => Ok(Self::Rounded),
            other => Err(UnknownThemeError(other.to_owned())),
        }
    }
}

impl ThemeRadius {
    fn radius_px(self) -> &'static str {
        match self {
            Self::Sharp => "4px",
            Self::Default => "10px",
            Self::Rounded => "16px",
        }
    }
}

/// Official `nsh-longbridge` theme preset metadata and bundled JSON source.
#[derive(Debug, Clone, Copy)]
pub struct HostThemePreset {
    pub id: ThemeId,
    pub name: &'static str,
    pub swatch: &'static str,
    pub light_bg: &'static str,
    pub dark_bg: &'static str,
    pub theme_json: Option<&'static str>,
}

pub const HOST_THEMES: &[HostThemePreset] = &[
    HostThemePreset {
        id: ThemeId::Neutral,
        name: "Neutral",
        swatch: "#e4e4e7",
        light_bg: "#ffffff",
        dark_bg: "#09090b",
        theme_json: None,
    },
    HostThemePreset {
        id: ThemeId::Green,
        name: "Green",
        swatch: "#34d399",
        light_bg: "#ffffff",
        dark_bg: "#09090b",
        theme_json: Some(GREEN_THEME_JSON),
    },
    HostThemePreset {
        id: ThemeId::Violet,
        name: "Violet",
        swatch: "#a78bfa",
        light_bg: "#ffffff",
        dark_bg: "#09090b",
        theme_json: Some(VIOLET_THEME_JSON),
    },
    HostThemePreset {
        id: ThemeId::Indigo,
        name: "Indigo",
        swatch: "#818cf8",
        light_bg: "#ffffff",
        dark_bg: "#09090b",
        theme_json: Some(INDIGO_THEME_JSON),
    },
    HostThemePreset {
        id: ThemeId::Blue,
        name: "Blue",
        swatch: "#60a5fa",
        light_bg: "#ffffff",
        dark_bg: "#09090b",
        theme_json: Some(BLUE_THEME_JSON),
    },
    HostThemePreset {
        id: ThemeId::Amber,
        name: "Amber",
        swatch: "#f59e0b",
        light_bg: "#ffffff",
        dark_bg: "#09090b",
        theme_json: Some(AMBER_THEME_JSON),
    },
    HostThemePreset {
        id: ThemeId::Rose,
        name: "Rose",
        swatch: "#fb7185",
        light_bg: "#ffffff",
        dark_bg: "#09090b",
        theme_json: Some(ROSE_THEME_JSON),
    },
];

fn merge_css_vars(target: &mut Map<String, Value>, raw_json: &str) {
    let Ok(parsed) = serde_json::from_str::<Value>(raw_json) else {
        return;
    };

    let Some(css_vars) = parsed.get("cssVars").and_then(Value::as_object) else {
        return;
    };

    for section in ["theme", "light", "dark"] {
        let Some(entries) = css_vars.get(section).and_then(Value::as_object) else {
            continue;
        };

        let dest = target
            .entry(section)
            .or_insert_with(|| Value::Object(Map::new()));

        if let Some(dest_obj) = dest.as_object_mut() {
            for (k, v) in entries {
                dest_obj.insert(k.clone(), v.clone());
            }
        }
    }
}

/// Clamps a requested base font size into the supported range.
pub fn clamp_font_size(size: u16) -> u16 {
    size.clamp(MIN_FONT_SIZE, MAX_FONT_SIZE)
}

impl ThemeSettings {
    pub fn preset(self) -> HostThemePreset {
        self.theme.preset()
    }

    pub fn is_dark_default(self) -> bool {
        !matches!(self.appearance, ThemeAppearanceMode::Light)
    }

    /// Serializes the active settings as an `nsh-longbridge` theme payload.
    pub fn to_json(self) -> Value {
        let preset = self.preset();
        let mut css_vars = Map::new();

        if let Some(raw) = preset.theme_json {
            merge_css_vars(&mut css_vars, raw);
        }

        if matches!(self.density, ThemeDensity::Compact) {
            merge_css_vars(&mut css_vars, COMPACT_DENSITY_JSON);
        }

        let base = clamp_font_size(self.font_size);
        let sm = base.saturating_sub(2).max(11);
        let xs = base.saturating_sub(4).max(10);
        let base_lh = ((f64::from(base) * 1.5).round()) as u16;
        let sm_lh = ((f64::from(sm) * 1.43).round()) as u16;
        let xs_lh = ((f64::from(xs) * 1.33).round()) as u16;

        let theme_section = css_vars
            .entry("theme")
            .or_insert_with(|| Value::Object(Map::new()));

        if let Some(obj) = theme_section.as_object_mut() {
            obj.insert(
                "radius".into(),
                Value::String(self.radius.radius_px().into()),
            );
            obj.insert("text-control".into(), Value::String(format!("{sm}px")));
            obj.insert("text-base".into(), Value::String(format!("{base}px")));
            obj.insert(
                "text-base--line-height".into(),
                Value::String(format!("{base_lh}px")),
            );
            obj.insert("text-sm".into(), Value::String(format!("{sm}px")));
            obj.insert(
                "text-sm--line-height".into(),
                Value::String(format!("{sm_lh}px")),
            );
            obj.insert("text-xs".into(), Value::String(format!("{xs}px")));
            obj.insert(
                "text-xs--line-height".into(),
                Value::String(format!("{xs_lh}px")),
            );
        }

        let appearance = match self.appearance {
            ThemeAppearanceMode::System => "system",
            ThemeAppearanceMode::Light => "light",
            ThemeAppearanceMode::Dark => "dark",
        };

        json!({
            "name": preset.name,
            "appearance": appearance,
            "cssVars": css_vars,
        })
    }

    /// Loads locally persisted theme preferences, falling back to defaults.
    pub fn load_local() -> Self {
        load_local_settings().unwrap_or_default()
    }

    /// Persists theme preferences locally for subsequent launches.
    pub fn save_local(self) {
        save_local_settings(self);
    }
}

impl HostThemePreset {
    pub fn to_json(self) -> Value {
        ThemeSettings {
            theme: self.id,
            ..ThemeSettings::default()
        }
        .to_json()
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn preferences_path() -> Option<std::path::PathBuf> {
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME")
        && !xdg.trim().is_empty()
    {
        return Some(
            std::path::PathBuf::from(xdg)
                .join("canopy")
                .join("preferences.json"),
        );
    }

    let home = std::env::var_os("HOME")?;
    let base = if cfg!(target_os = "ios") {
        std::path::PathBuf::from(home)
            .join("Library")
            .join("Application Support")
            .join("canopy")
    } else {
        std::path::PathBuf::from(home)
            .join(".config")
            .join("canopy")
    };

    Some(base.join("preferences.json"))
}

#[cfg(not(target_arch = "wasm32"))]
fn load_local_settings() -> Option<ThemeSettings> {
    let path = preferences_path()?;
    let contents = std::fs::read_to_string(path).ok()?;
    let mut settings = serde_json::from_str::<ThemeSettings>(&contents).ok()?;

    settings.font_size = clamp_font_size(settings.font_size);
    Some(settings)
}

#[cfg(not(target_arch = "wasm32"))]
fn save_local_settings(settings: ThemeSettings) {
    let Some(path) = preferences_path() else {
        return;
    };

    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }

    if let Ok(json) = serde_json::to_string_pretty(&settings) {
        let _ = std::fs::write(path, json);
    }
}

#[cfg(target_arch = "wasm32")]
const WEB_THEME_STORAGE_KEY: &str = "canopy.theme";

#[cfg(target_arch = "wasm32")]
fn load_local_settings() -> Option<ThemeSettings> {
    let storage = web_sys::window()?.local_storage().ok()??;
    let raw = storage.get_item(WEB_THEME_STORAGE_KEY).ok()??;
    let mut settings = serde_json::from_str::<ThemeSettings>(&raw).ok()?;

    settings.font_size = clamp_font_size(settings.font_size);
    Some(settings)
}

#[cfg(target_arch = "wasm32")]
fn save_local_settings(settings: ThemeSettings) {
    let Some(window) = web_sys::window() else {
        return;
    };

    let Ok(Some(storage)) = window.local_storage() else {
        return;
    };

    if let Ok(raw) = serde_json::to_string(&settings) {
        let _ = storage.set_item(WEB_THEME_STORAGE_KEY, &raw);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_id_parses_official_and_legacy_names() {
        assert_eq!("Canopy Paper".parse::<ThemeId>().unwrap(), ThemeId::Neutral);
        assert_eq!("forest".parse::<ThemeId>().unwrap(), ThemeId::Green);
        assert_eq!("green".parse::<ThemeId>().unwrap(), ThemeId::Green);
        assert_eq!("midnight".parse::<ThemeId>().unwrap(), ThemeId::Blue);
        assert_eq!("violet".parse::<ThemeId>().unwrap(), ThemeId::Violet);
        assert_eq!("indigo".parse::<ThemeId>().unwrap(), ThemeId::Indigo);
        assert!("unknown".parse::<ThemeId>().is_err());
    }

    #[test]
    fn theme_settings_merges_official_preset_density_and_font_scale() {
        let json = ThemeSettings {
            theme: ThemeId::Green,
            appearance: ThemeAppearanceMode::System,
            density: ThemeDensity::Compact,
            radius: ThemeRadius::Rounded,
            font_size: 18,
        }
        .to_json();

        assert_eq!(json["appearance"], "system");
        assert_eq!(json["cssVars"]["theme"]["radius"], "16px");
        assert_eq!(json["cssVars"]["theme"]["control-height"], "28px");
        assert_eq!(json["cssVars"]["theme"]["text-base"], "18px");
        assert_eq!(json["cssVars"]["theme"]["text-control"], "16px");
        assert!(json["cssVars"]["light"]["primary"].is_string());
        assert!(json["cssVars"]["dark"]["primary"].is_string());
        assert_ne!(
            json["cssVars"]["light"]["primary"],
            json["cssVars"]["dark"]["primary"],
        );
    }
}

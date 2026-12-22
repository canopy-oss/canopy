use std::{fmt, str::FromStr};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Identifier for a built-in host theme preset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ThemeId {
    #[default]
    Forest,
    Midnight,
    Paper,
}

/// Errors returned when parsing a [`ThemeId`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("unknown host theme '{0}'")]
pub struct UnknownThemeError(String);

impl ThemeId {
    pub const ALL: &[Self] = &[Self::Forest, Self::Midnight, Self::Paper];

    pub fn preset(self) -> HostThemePreset {
        HostThemePreset::from(self)
    }

    pub fn display_name(self) -> &'static str {
        self.preset().name
    }
}

impl From<ThemeId> for HostThemePreset {
    fn from(id: ThemeId) -> Self {
        match id {
            ThemeId::Forest => HOST_THEMES[0],
            ThemeId::Midnight => HOST_THEMES[1],
            ThemeId::Paper => HOST_THEMES[2],
        }
    }
}

impl FromStr for ThemeId {
    type Err = UnknownThemeError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.trim().to_ascii_lowercase().as_str() {
            "forest" | "canopy forest" => Ok(Self::Forest),
            "midnight" | "canopy midnight" => Ok(Self::Midnight),
            "paper" | "canopy paper" => Ok(Self::Paper),
            other => Err(UnknownThemeError(other.to_owned())),
        }
    }
}

impl fmt::Display for ThemeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.display_name())
    }
}

/// Host-owned theme preset inherited by all mounted Canopy plugins.
#[derive(Debug, Clone, Copy)]
pub struct HostThemePreset {
    pub id: ThemeId,
    pub name: &'static str,
    pub dark: bool,
    pub background: &'static str,
    pub foreground: &'static str,
    pub card: &'static str,
    pub field: &'static str,
    pub secondary: &'static str,
    pub primary: &'static str,
    pub primary_foreground: &'static str,
    pub muted: &'static str,
    pub muted_foreground: &'static str,
    pub border: &'static str,
    pub input: &'static str,
    pub destructive: &'static str,
    pub destructive_foreground: &'static str,
}

pub const HOST_THEMES: &[HostThemePreset] = &[
    HostThemePreset {
        id: ThemeId::Forest,
        name: "Canopy Forest",
        dark: true,
        background: "#0f1412",
        foreground: "#edf3f0",
        card: "#161d1a",
        field: "#111815",
        secondary: "#202a25",
        primary: "#34d399",
        primary_foreground: "#04160e",
        muted: "#1c2521",
        muted_foreground: "#8fa399",
        border: "#283630",
        input: "#30423a",
        destructive: "#f87171",
        destructive_foreground: "#1c0606",
    },
    HostThemePreset {
        id: ThemeId::Midnight,
        name: "Canopy Midnight",
        dark: true,
        background: "#0e1117",
        foreground: "#eef1f8",
        card: "#161b24",
        field: "#11151d",
        secondary: "#212836",
        primary: "#60a5fa",
        primary_foreground: "#061429",
        muted: "#1b212d",
        muted_foreground: "#8e9bb2",
        border: "#293244",
        input: "#333f55",
        destructive: "#fb7185",
        destructive_foreground: "#1f050b",
    },
    HostThemePreset {
        id: ThemeId::Paper,
        name: "Canopy Paper",
        dark: false,
        background: "#f6f7f9",
        foreground: "#111827",
        card: "#ffffff",
        field: "#ffffff",
        secondary: "#eef0f4",
        primary: "#0f766e",
        primary_foreground: "#ffffff",
        muted: "#eceff3",
        muted_foreground: "#5c6678",
        border: "#dcdfe6",
        input: "#cbd1dc",
        destructive: "#dc2626",
        destructive_foreground: "#ffffff",
    },
];

impl HostThemePreset {
    pub fn to_json(self) -> Value {
        Value::from(self)
    }
}

impl From<HostThemePreset> for Value {
    fn from(preset: HostThemePreset) -> Self {
        let vars = json!({
            "background": preset.background,
            "foreground": preset.foreground,
            "card": preset.card,
            "card-foreground": preset.foreground,
            "popover": preset.card,
            "popover-foreground": preset.foreground,
            "field": preset.field,
            "raised": preset.secondary,
            "secondary": preset.secondary,
            "secondary-foreground": preset.foreground,
            "primary": preset.primary,
            "primary-foreground": preset.primary_foreground,
            "muted": preset.muted,
            "muted-foreground": preset.muted_foreground,
            "accent": preset.secondary,
            "accent-foreground": preset.foreground,
            "border": preset.border,
            "input": preset.input,
            "ring": preset.primary,
            "destructive": preset.destructive,
            "destructive-foreground": preset.destructive_foreground,
        });

        json!({
            "name": preset.name,
            "appearance": if preset.dark { "dark" } else { "light" },
            "cssVars": {
                "theme": {
                    "radius": "8px",
                    "radius-card": "12px",
                    "radius-control": "7px",
                },
                "light": vars,
                "dark": vars,
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_id_parses_display_and_short_names() {
        assert_eq!("Canopy Paper".parse::<ThemeId>().unwrap(), ThemeId::Paper);
        assert_eq!("midnight".parse::<ThemeId>().unwrap(), ThemeId::Midnight);
        assert_eq!("forest".parse::<ThemeId>().unwrap(), ThemeId::Forest);
        assert!("unknown".parse::<ThemeId>().is_err());
    }
}

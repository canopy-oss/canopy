use std::{fmt, str::FromStr};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Identifier for a built-in host theme preset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeId {
    #[default]
    Forest,
    Neutral,
    Ocean,
    Indigo,
    Rose,
    Amber,
}

/// Appearance mode controlling whether light, dark, or system colors are used.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeAppearanceMode {
    System,
    Light,
    #[default]
    Dark,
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

/// Active host look-and-feel settings inherited by all mounted Canopy plugins.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThemeSettings {
    pub theme: ThemeId,
    pub appearance: ThemeAppearanceMode,
    pub radius: ThemeRadius,
}

/// Errors returned when parsing a [`ThemeId`], [`ThemeAppearanceMode`], or [`ThemeRadius`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("unknown host theme setting '{0}'")]
pub struct UnknownThemeError(String);

impl ThemeId {
    pub const ALL: &[Self] = &[
        Self::Forest,
        Self::Neutral,
        Self::Ocean,
        Self::Indigo,
        Self::Rose,
        Self::Amber,
    ];

    pub fn preset(self) -> HostThemePreset {
        HostThemePreset::from(self)
    }

    pub fn slug(self) -> &'static str {
        match self {
            Self::Forest => "forest",
            Self::Neutral => "neutral",
            Self::Ocean => "ocean",
            Self::Indigo => "indigo",
            Self::Rose => "rose",
            Self::Amber => "amber",
        }
    }

    pub fn display_name(self) -> &'static str {
        self.preset().name
    }
}

impl From<ThemeId> for HostThemePreset {
    fn from(id: ThemeId) -> Self {
        match id {
            ThemeId::Forest => HOST_THEMES[0],
            ThemeId::Neutral => HOST_THEMES[1],
            ThemeId::Ocean => HOST_THEMES[2],
            ThemeId::Indigo => HOST_THEMES[3],
            ThemeId::Rose => HOST_THEMES[4],
            ThemeId::Amber => HOST_THEMES[5],
        }
    }
}

impl FromStr for ThemeId {
    type Err = UnknownThemeError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.trim().to_ascii_lowercase().as_str() {
            "forest" | "canopy forest" => Ok(Self::Forest),
            "neutral" | "zinc" | "paper" | "canopy paper" => Ok(Self::Neutral),
            "ocean" | "midnight" | "canopy midnight" => Ok(Self::Ocean),
            "indigo" | "violet" => Ok(Self::Indigo),
            "rose" | "crimson" => Ok(Self::Rose),
            "amber" | "gold" => Ok(Self::Amber),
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
    fn tokens(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Sharp => ("4px", "6px", "4px"),
            Self::Default => ("8px", "12px", "7px"),
            Self::Rounded => ("14px", "18px", "12px"),
        }
    }
}

/// Color token palette for one appearance (light or dark) of a host theme preset.
#[derive(Debug, Clone, Copy)]
pub struct ThemePalette {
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

impl ThemePalette {
    fn to_vars(self) -> Value {
        json!({
            "background": self.background,
            "foreground": self.foreground,
            "card": self.card,
            "card-foreground": self.foreground,
            "popover": self.card,
            "popover-foreground": self.foreground,
            "field": self.field,
            "raised": self.secondary,
            "secondary": self.secondary,
            "secondary-foreground": self.foreground,
            "primary": self.primary,
            "primary-foreground": self.primary_foreground,
            "muted": self.muted,
            "muted-foreground": self.muted_foreground,
            "accent": self.secondary,
            "accent-foreground": self.foreground,
            "border": self.border,
            "input": self.input,
            "ring": self.primary,
            "destructive": self.destructive,
            "destructive-foreground": self.destructive_foreground,
        })
    }
}

/// Host-owned theme preset with both light and dark palettes.
#[derive(Debug, Clone, Copy)]
pub struct HostThemePreset {
    pub id: ThemeId,
    pub name: &'static str,
    pub swatch: &'static str,
    pub light: ThemePalette,
    pub dark: ThemePalette,
}

pub const HOST_THEMES: &[HostThemePreset] = &[
    HostThemePreset {
        id: ThemeId::Forest,
        name: "Forest",
        swatch: "#34d399",
        light: ThemePalette {
            background: "#f6f8f7",
            foreground: "#101916",
            card: "#ffffff",
            field: "#ffffff",
            secondary: "#eaf0ed",
            primary: "#0f766e",
            primary_foreground: "#ffffff",
            muted: "#eef3f0",
            muted_foreground: "#566861",
            border: "#d7e1dc",
            input: "#c5d3cc",
            destructive: "#dc2626",
            destructive_foreground: "#ffffff",
        },
        dark: ThemePalette {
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
    },
    HostThemePreset {
        id: ThemeId::Neutral,
        name: "Neutral",
        swatch: "#71717a",
        light: ThemePalette {
            background: "#fafafa",
            foreground: "#18181b",
            card: "#ffffff",
            field: "#ffffff",
            secondary: "#f4f4f5",
            primary: "#18181b",
            primary_foreground: "#fafafa",
            muted: "#f4f4f5",
            muted_foreground: "#71717a",
            border: "#e4e4e7",
            input: "#d4d4d8",
            destructive: "#dc2626",
            destructive_foreground: "#ffffff",
        },
        dark: ThemePalette {
            background: "#09090b",
            foreground: "#fafafa",
            card: "#121215",
            field: "#0d0d10",
            secondary: "#27272a",
            primary: "#fafafa",
            primary_foreground: "#18181b",
            muted: "#1c1c20",
            muted_foreground: "#a1a1aa",
            border: "#27272a",
            input: "#3f3f46",
            destructive: "#f87171",
            destructive_foreground: "#1c0606",
        },
    },
    HostThemePreset {
        id: ThemeId::Ocean,
        name: "Ocean",
        swatch: "#38bdf8",
        light: ThemePalette {
            background: "#f5f8fc",
            foreground: "#0f172a",
            card: "#ffffff",
            field: "#ffffff",
            secondary: "#e9eff7",
            primary: "#0284c7",
            primary_foreground: "#ffffff",
            muted: "#edf2f8",
            muted_foreground: "#5b6b82",
            border: "#d6e0ec",
            input: "#c3d2e3",
            destructive: "#e11d48",
            destructive_foreground: "#ffffff",
        },
        dark: ThemePalette {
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
    },
    HostThemePreset {
        id: ThemeId::Indigo,
        name: "Indigo",
        swatch: "#818cf8",
        light: ThemePalette {
            background: "#f7f7fc",
            foreground: "#17152a",
            card: "#ffffff",
            field: "#ffffff",
            secondary: "#ededf8",
            primary: "#4f46e5",
            primary_foreground: "#ffffff",
            muted: "#f0f0f9",
            muted_foreground: "#62607d",
            border: "#dcdcef",
            input: "#cacae6",
            destructive: "#dc2626",
            destructive_foreground: "#ffffff",
        },
        dark: ThemePalette {
            background: "#10101a",
            foreground: "#eff0fa",
            card: "#171726",
            field: "#12121f",
            secondary: "#232338",
            primary: "#818cf8",
            primary_foreground: "#0e0c29",
            muted: "#1d1d30",
            muted_foreground: "#9796b5",
            border: "#2c2c46",
            input: "#39395a",
            destructive: "#fb7185",
            destructive_foreground: "#1f050b",
        },
    },
    HostThemePreset {
        id: ThemeId::Rose,
        name: "Rose",
        swatch: "#fb7185",
        light: ThemePalette {
            background: "#fbf7f8",
            foreground: "#1f1215",
            card: "#ffffff",
            field: "#ffffff",
            secondary: "#f6ebee",
            primary: "#e11d48",
            primary_foreground: "#ffffff",
            muted: "#f7eef0",
            muted_foreground: "#785a62",
            border: "#ebd9de",
            input: "#dfc4cc",
            destructive: "#be123c",
            destructive_foreground: "#ffffff",
        },
        dark: ThemePalette {
            background: "#161012",
            foreground: "#f8eef0",
            card: "#1f1619",
            field: "#191214",
            secondary: "#2e2025",
            primary: "#fb7185",
            primary_foreground: "#27060d",
            muted: "#261b1f",
            muted_foreground: "#b0939b",
            border: "#3b2930",
            input: "#4d363e",
            destructive: "#f87171",
            destructive_foreground: "#1c0606",
        },
    },
    HostThemePreset {
        id: ThemeId::Amber,
        name: "Amber",
        swatch: "#f59e0b",
        light: ThemePalette {
            background: "#faf8f5",
            foreground: "#1c160e",
            card: "#ffffff",
            field: "#ffffff",
            secondary: "#f3ede3",
            primary: "#d97706",
            primary_foreground: "#ffffff",
            muted: "#f5efe6",
            muted_foreground: "#756552",
            border: "#e8dfd0",
            input: "#dbceb9",
            destructive: "#dc2626",
            destructive_foreground: "#ffffff",
        },
        dark: ThemePalette {
            background: "#15120e",
            foreground: "#f7f2ea",
            card: "#1e1913",
            field: "#18140f",
            secondary: "#2c241b",
            primary: "#f59e0b",
            primary_foreground: "#1f1202",
            muted: "#241e17",
            muted_foreground: "#ad9d88",
            border: "#382e22",
            input: "#4a3d2d",
            destructive: "#f87171",
            destructive_foreground: "#1c0606",
        },
    },
];

impl ThemeSettings {
    pub fn preset(self) -> HostThemePreset {
        self.theme.preset()
    }

    pub fn is_dark_default(self) -> bool {
        !matches!(self.appearance, ThemeAppearanceMode::Light)
    }

    pub fn to_json(self) -> Value {
        let preset = self.preset();
        let light_vars = preset.light.to_vars();
        let dark_vars = preset.dark.to_vars();

        let (resolved_light, resolved_dark, appearance) = match self.appearance {
            ThemeAppearanceMode::System => (light_vars, dark_vars, "system"),
            ThemeAppearanceMode::Light => (light_vars.clone(), light_vars, "light"),
            ThemeAppearanceMode::Dark => (dark_vars.clone(), dark_vars, "dark"),
        };

        let (radius, radius_card, radius_control) = self.radius.tokens();

        json!({
            "name": preset.name,
            "appearance": appearance,
            "cssVars": {
                "theme": {
                    "radius": radius,
                    "radius-card": radius_card,
                    "radius-control": radius_control,
                },
                "light": resolved_light,
                "dark": resolved_dark,
            }
        })
    }
}

impl HostThemePreset {
    pub fn to_json(self) -> Value {
        ThemeSettings {
            theme: self.id,
            appearance: ThemeAppearanceMode::Dark,
            radius: ThemeRadius::Default,
        }
        .to_json()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_id_parses_display_and_legacy_names() {
        assert_eq!("Canopy Paper".parse::<ThemeId>().unwrap(), ThemeId::Neutral);
        assert_eq!("midnight".parse::<ThemeId>().unwrap(), ThemeId::Ocean);
        assert_eq!("forest".parse::<ThemeId>().unwrap(), ThemeId::Forest);
        assert_eq!("indigo".parse::<ThemeId>().unwrap(), ThemeId::Indigo);
        assert!("unknown".parse::<ThemeId>().is_err());
    }

    #[test]
    fn theme_settings_system_emits_distinct_light_and_dark_vars() {
        let json = ThemeSettings {
            theme: ThemeId::Forest,
            appearance: ThemeAppearanceMode::System,
            radius: ThemeRadius::Rounded,
        }
        .to_json();

        assert_ne!(json["cssVars"]["light"]["background"], json["cssVars"]["dark"]["background"]);
        assert_eq!(json["cssVars"]["theme"]["radius"], "14px");
    }
}

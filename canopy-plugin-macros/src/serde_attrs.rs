use std::str::FromStr;

use darling::{FromAttributes, util::Override};
use heck::{
    ToKebabCase, ToLowerCamelCase, ToShoutyKebabCase, ToShoutySnakeCase, ToSnakeCase,
    ToUpperCamelCase,
};
use syn::Attribute;

#[derive(Clone, Copy)]
pub enum RenameRule {
    LowerCase,
    UpperCase,
    PascalCase,
    CamelCase,
    SnakeCase,
    ScreamingSnakeCase,
    KebabCase,
    ScreamingKebabCase,
}

impl FromStr for RenameRule {
    type Err = ();

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "lowercase" => Ok(Self::LowerCase),
            "UPPERCASE" => Ok(Self::UpperCase),
            "PascalCase" => Ok(Self::PascalCase),
            "camelCase" => Ok(Self::CamelCase),
            "snake_case" => Ok(Self::SnakeCase),
            "SCREAMING_SNAKE_CASE" => Ok(Self::ScreamingSnakeCase),
            "kebab-case" => Ok(Self::KebabCase),
            "SCREAMING-KEBAB-CASE" => Ok(Self::ScreamingKebabCase),
            _ => Err(()),
        }
    }
}

impl RenameRule {
    pub fn apply(self, name: &str) -> String {
        match self {
            Self::LowerCase => name.to_ascii_lowercase(),
            Self::UpperCase => name.to_ascii_uppercase(),
            Self::PascalCase => name.to_upper_camel_case(),
            Self::CamelCase => name.to_lower_camel_case(),
            Self::SnakeCase => name.to_snake_case(),
            Self::ScreamingSnakeCase => name.to_shouty_snake_case(),
            Self::KebabCase => name.to_kebab_case(),
            Self::ScreamingKebabCase => name.to_shouty_kebab_case(),
        }
    }
}

#[derive(Default, FromAttributes)]
#[darling(attributes(serde), allow_unknown_fields)]
struct RawContainerSerdeAttrs {
    #[darling(default)]
    rename_all: Option<String>,
}

#[derive(Default, FromAttributes)]
#[darling(attributes(serde), allow_unknown_fields)]
struct RawMemberSerdeAttrs {
    #[darling(default)]
    rename: Option<String>,
    #[darling(default)]
    skip: bool,
    #[darling(default)]
    skip_deserializing: bool,
    #[darling(default)]
    default: Option<Override<String>>,
}

#[derive(Default)]
pub struct ContainerSerdeAttrs {
    pub rename_all: Option<RenameRule>,
}

#[derive(Default)]
pub struct MemberSerdeAttrs {
    pub rename: Option<String>,
    pub skip: bool,
    pub default: bool,
}

pub fn parse_container_serde_attrs(attrs: &[Attribute]) -> ContainerSerdeAttrs {
    let raw = RawContainerSerdeAttrs::from_attributes(attrs).unwrap_or_default();

    ContainerSerdeAttrs {
        rename_all: raw.rename_all.as_deref().and_then(|s| s.parse().ok()),
    }
}

pub fn parse_member_serde_attrs(attrs: &[Attribute]) -> MemberSerdeAttrs {
    let raw = RawMemberSerdeAttrs::from_attributes(attrs).unwrap_or_default();

    MemberSerdeAttrs {
        rename: raw.rename,
        skip: raw.skip || raw.skip_deserializing,
        default: raw.default.is_some(),
    }
}

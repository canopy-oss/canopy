use std::str::FromStr;

use darling::{FromAttributes, util::Override};
use heck::{
    ToKebabCase, ToLowerCamelCase, ToShoutyKebabCase, ToShoutySnakeCase, ToSnakeCase,
    ToUpperCamelCase,
};
use syn::Attribute;

#[derive(Clone, Copy)]
pub enum RenameRule {
    Lower,
    Upper,
    Pascal,
    Camel,
    Snake,
    ScreamingSnake,
    Kebab,
    ScreamingKebab,
}

impl FromStr for RenameRule {
    type Err = ();

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "lowercase" => Ok(Self::Lower),
            "UPPERCASE" => Ok(Self::Upper),
            "PascalCase" => Ok(Self::Pascal),
            "camelCase" => Ok(Self::Camel),
            "snake_case" => Ok(Self::Snake),
            "SCREAMING_SNAKE_CASE" => Ok(Self::ScreamingSnake),
            "kebab-case" => Ok(Self::Kebab),
            "SCREAMING-KEBAB-CASE" => Ok(Self::ScreamingKebab),
            _ => Err(()),
        }
    }
}

impl RenameRule {
    pub fn apply(self, name: &str) -> String {
        match self {
            Self::Lower => name.to_ascii_lowercase(),
            Self::Upper => name.to_ascii_uppercase(),
            Self::Pascal => name.to_upper_camel_case(),
            Self::Camel => name.to_lower_camel_case(),
            Self::Snake => name.to_snake_case(),
            Self::ScreamingSnake => name.to_shouty_snake_case(),
            Self::Kebab => name.to_kebab_case(),
            Self::ScreamingKebab => name.to_shouty_kebab_case(),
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

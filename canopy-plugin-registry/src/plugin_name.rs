use std::{fmt, str::FromStr};

/// A `namespace/plugin` name of at most 255 bytes. Both components contain
/// lowercase ASCII letters and digits, with single underscores between them.
#[derive(Debug, Clone, Hash, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub struct PluginName(String);

impl PluginName {
    pub fn new(value: impl Into<String>) -> Result<Self, InvalidName> {
        let value = value.into();

        if value.len() > 255 {
            return Err(InvalidName);
        }

        let (namespace, plugin) = value.split_once('/').ok_or(InvalidName)?;

        if !valid_component(namespace) || !valid_component(plugin) {
            return Err(InvalidName);
        }

        Ok(Self(value))
    }

    pub fn new_unchecked(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl FromStr for PluginName {
    type Err = InvalidName;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::new(value)
    }
}

impl TryFrom<String> for PluginName {
    type Error = InvalidName;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl fmt::Display for PluginName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error(
    "invalid plugin name: expected namespace/plugin with lowercase ASCII letters, digits, and single internal underscores, at most 255 bytes"
)]
pub struct InvalidName;

fn valid_component(value: &str) -> bool {
    value.split('_').all(|part| {
        !part.is_empty()
            && part
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
    })
}

#[cfg(test)]
mod tests {
    use super::{InvalidName, PluginName};

    #[test]
    fn accepts_valid_names_without_changing_them() {
        for value in [
            "tomleavy/myplugin",
            "tom_leavy/my_plugin2",
            "a/b",
            "1/2",
            "a_1_b/2_c_3",
        ] {
            let name = PluginName::new(value).unwrap();

            assert_eq!(name.as_str(), value);
            assert_eq!(name.to_string(), value);
        }
    }

    #[test]
    fn rejects_invalid_names_through_every_constructor() {
        for value in [
            "",
            "myplugin",
            "/",
            "/myplugin",
            "tomleavy/",
            "tomleavy//myplugin",
            "tomleavy/myplugin/v2",
            "TomLeavy/myplugin",
            "tomleavy/MyPlugin",
            "_tomleavy/myplugin",
            "tomleavy_/myplugin",
            "tomleavy/_myplugin",
            "tomleavy/myplugin_",
            "tom__leavy/myplugin",
            "tomleavy/my__plugin",
            "tom-leavy/myplugin",
            "tomleavy/my.plugin",
            "tomleavy/myplugin:1.0",
            "tomleavy/myplugin@sha256:abc",
            " tomleavy/myplugin",
            "tomleavy/myplugin ",
            "tomleavy/my plugin",
            "tomleavy/myplugin\n",
            "tomleavy/my\0plugin",
            "tomleavy\\myplugin",
            "tomleavy/../myplugin",
            "tömleavy/myplugin",
            "tomleavy/插件",
        ] {
            assert_eq!(PluginName::new(value), Err(InvalidName), "{value:?}");
            assert_eq!(value.parse::<PluginName>(), Err(InvalidName), "{value:?}");

            assert_eq!(
                PluginName::try_from(value.to_owned()),
                Err(InvalidName),
                "{value:?}"
            );
        }
    }

    #[test]
    fn enforces_total_length_limit() {
        let maximum = format!("a/{}", "b".repeat(253));
        let too_long = format!("{maximum}b");

        assert_eq!(PluginName::new(&maximum).unwrap().as_str(), maximum);
        assert_eq!(PluginName::new(too_long), Err(InvalidName));
    }

    #[test]
    fn supports_parsing_and_owned_string_conversion() {
        let value = "tomleavy/myplugin";
        let expected = PluginName::new(value).unwrap();

        assert_eq!(value.parse::<PluginName>().unwrap(), expected);
        assert_eq!(PluginName::try_from(value.to_owned()).unwrap(), expected);
    }
}

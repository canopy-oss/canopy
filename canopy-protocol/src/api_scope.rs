use std::str::FromStr;

/// OAuth permissions for the Canopy REST API.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ApiScope {
    Read,
    Write,
}

impl ApiScope {
    pub const ALL: [Self; 2] = [Self::Read, Self::Write];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Read => "api:read",
            Self::Write => "api:write",
        }
    }
}

impl From<ApiScope> for String {
    fn from(scope: ApiScope) -> Self {
        scope.as_str().to_owned()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("unknown Canopy API scope")]
pub struct InvalidApiScope;

impl FromStr for ApiScope {
    type Err = InvalidApiScope;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|scope| scope.as_str() == value)
            .ok_or(InvalidApiScope)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_protocol_scope_names() {
        for (scope, name) in [(ApiScope::Read, "api:read"), (ApiScope::Write, "api:write")] {
            assert_eq!(String::from(scope), name);
            assert_eq!(name.parse(), Ok(scope));
        }
    }

    #[test]
    fn rejects_other_resources_and_invalid_scope_names() {
        for name in [
            "",
            "api:READ",
            "api:read ",
            "api:read api:write",
            "mcp:access",
            "api:admin",
        ] {
            assert_eq!(name.parse::<ApiScope>(), Err(InvalidApiScope));
        }
    }
}

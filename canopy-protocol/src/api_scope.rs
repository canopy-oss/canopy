use std::str::FromStr;

/// Permissions for the Canopy REST API.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ApiScope {
    Read,
    Write,
    AdminRead,
    AdminWrite,
}

impl ApiScope {
    pub const STANDARD: [Self; 2] = [Self::Read, Self::Write];
    pub const ALL: [Self; 4] = [Self::Read, Self::Write, Self::AdminRead, Self::AdminWrite];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Read => "api:read",
            Self::Write => "api:write",
            Self::AdminRead => "api:admin:read",
            Self::AdminWrite => "api:admin:write",
        }
    }

    pub const fn requires_management_role(self) -> bool {
        matches!(self, Self::AdminRead | Self::AdminWrite)
    }
}

impl std::fmt::Display for ApiScope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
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

/// Permissions for the Canopy MCP server.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum McpScope {
    Access,
}

impl McpScope {
    pub const ALL: [Self; 1] = [Self::Access];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Access => "mcp:access",
        }
    }
}

impl std::fmt::Display for McpScope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl From<McpScope> for String {
    fn from(scope: McpScope) -> Self {
        scope.as_str().to_owned()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("unknown Canopy MCP scope")]
pub struct InvalidMcpScope;

impl FromStr for McpScope {
    type Err = InvalidMcpScope;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|scope| scope.as_str() == value)
            .ok_or(InvalidMcpScope)
    }
}

/// Authorization scope across Canopy API and MCP resources.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Scope {
    Api(ApiScope),
    Mcp(McpScope),
}

impl Scope {
    pub const ALL: [Self; 5] = [
        Self::Api(ApiScope::Read),
        Self::Api(ApiScope::Write),
        Self::Api(ApiScope::AdminRead),
        Self::Api(ApiScope::AdminWrite),
        Self::Mcp(McpScope::Access),
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Api(scope) => scope.as_str(),
            Self::Mcp(scope) => scope.as_str(),
        }
    }

    pub const fn requires_management_role(self) -> bool {
        match self {
            Self::Api(scope) => scope.requires_management_role(),
            Self::Mcp(_) => false,
        }
    }
}

impl From<ApiScope> for Scope {
    fn from(scope: ApiScope) -> Self {
        Self::Api(scope)
    }
}

impl From<McpScope> for Scope {
    fn from(scope: McpScope) -> Self {
        Self::Mcp(scope)
    }
}

impl std::fmt::Display for Scope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl From<Scope> for String {
    fn from(scope: Scope) -> Self {
        scope.as_str().to_owned()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("unknown Canopy scope")]
pub struct InvalidScope;

impl FromStr for Scope {
    type Err = InvalidScope;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        if let Ok(api) = value.parse::<ApiScope>() {
            return Ok(Self::Api(api));
        }

        if let Ok(mcp) = value.parse::<McpScope>() {
            return Ok(Self::Mcp(mcp));
        }

        Err(InvalidScope)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_protocol_scope_names() {
        for (scope, name) in [
            (ApiScope::Read, "api:read"),
            (ApiScope::Write, "api:write"),
            (ApiScope::AdminRead, "api:admin:read"),
            (ApiScope::AdminWrite, "api:admin:write"),
        ] {
            assert_eq!(String::from(scope), name);
            assert_eq!(name.parse(), Ok(scope));
            assert_eq!(name.parse::<Scope>(), Ok(Scope::Api(scope)));
        }

        assert_eq!(String::from(McpScope::Access), "mcp:access");
        assert_eq!("mcp:access".parse::<McpScope>(), Ok(McpScope::Access));

        assert_eq!(
            "mcp:access".parse::<Scope>(),
            Ok(Scope::Mcp(McpScope::Access))
        );
    }

    #[test]
    fn marks_only_admin_scopes_as_requiring_management_role() {
        assert!(!ApiScope::Read.requires_management_role());
        assert!(!ApiScope::Write.requires_management_role());
        assert!(ApiScope::AdminRead.requires_management_role());
        assert!(ApiScope::AdminWrite.requires_management_role());
        assert!(!Scope::Mcp(McpScope::Access).requires_management_role());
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

        for name in ["", "api:admin", "mcp:read", "api:read api:write"] {
            assert_eq!(name.parse::<Scope>(), Err(InvalidScope));
        }
    }
}

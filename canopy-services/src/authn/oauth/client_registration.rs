use canopy_protocol::{ApiScope, CLI_CLIENT_ID, DESKTOP_CLIENT_ID, MOBILE_CLIENT_ID};
use oauth_as::{Client, ClientAuth, ClientId, GrantType, ScopeSet};

const CLI_NAME: &str = "Canopy CLI";
const DESKTOP_NAME: &str = "Canopy Desktop";
const MOBILE_NAME: &str = "Canopy Mobile";

const LOOPBACK_REDIRECT_URI: &str = "http://127.0.0.1:49152/callback";
const MOBILE_REDIRECT_URI: &str = "canopy://callback";

/// Metadata for a built-in first-party Canopy OAuth client.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FirstPartyClientInfo {
    pub name: &'static str,
    pub requires_consent: bool,
}

/// Returns the built-in metadata for a registered first-party OAuth `client_id`.
pub(crate) fn first_party_client_info(client_id: &str) -> Option<FirstPartyClientInfo> {
    match client_id {
        CLI_CLIENT_ID => Some(FirstPartyClientInfo {
            name: CLI_NAME,
            requires_consent: true,
        }),
        DESKTOP_CLIENT_ID => Some(FirstPartyClientInfo {
            name: DESKTOP_NAME,
            requires_consent: false,
        }),
        MOBILE_CLIENT_ID => Some(FirstPartyClientInfo {
            name: MOBILE_NAME,
            requires_consent: false,
        }),
        _ => None,
    }
}

fn public_native_client(
    client_id: &str,
    name: &str,
    redirect_uri: &str,
) -> anyhow::Result<Client> {
    Ok(Client {
        client_id: ClientId::new(client_id),
        auth: ClientAuth::Public,
        name: Some(name.to_owned()),
        redirect_uris: vec![redirect_uri.into()],
        grant_types: vec![GrantType::AuthorizationCode, GrantType::RefreshToken],
        allowed_scopes: ScopeSet::from_tokens(ApiScope::ALL)?,
        default_scopes: ScopeSet::from_tokens([ApiScope::Read])?,
        registration: None,
    })
}

/// Public OAuth client for the Canopy CLI with a loopback callback.
pub fn cli_client() -> anyhow::Result<Client> {
    public_native_client(CLI_CLIENT_ID, CLI_NAME, LOOPBACK_REDIRECT_URI)
}

/// Public OAuth client for the Canopy desktop app with a loopback callback.
pub fn desktop_client() -> anyhow::Result<Client> {
    public_native_client(DESKTOP_CLIENT_ID, DESKTOP_NAME, LOOPBACK_REDIRECT_URI)
}

/// Public OAuth client for the Canopy mobile app with a custom URI scheme callback.
pub fn mobile_client() -> anyhow::Result<Client> {
    public_native_client(MOBILE_CLIENT_ID, MOBILE_NAME, MOBILE_REDIRECT_URI)
}

/// Returns all built-in first-party Canopy OAuth clients.
pub fn first_party_clients() -> anyhow::Result<Vec<Client>> {
    Ok(vec![cli_client()?, desktop_client()?, mobile_client()?])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_party_clients_have_distinct_ids_names_and_redirects() {
        let clients = first_party_clients().unwrap();

        assert_eq!(clients.len(), 3);

        let cli = &clients[0];

        assert_eq!(cli.client_id.as_str(), "canopy-cli");
        assert_eq!(cli.name.as_deref(), Some("Canopy CLI"));
        assert_eq!(cli.auth, ClientAuth::Public);
        assert_eq!(cli.redirect_uris, ["http://127.0.0.1:49152/callback"]);

        assert_eq!(
            cli.grant_types,
            [GrantType::AuthorizationCode, GrantType::RefreshToken]
        );

        assert_eq!(
            cli.allowed_scopes,
            ScopeSet::parse("api:read api:write api:admin:read api:admin:write").unwrap()
        );

        assert_eq!(cli.default_scopes, ScopeSet::parse("api:read").unwrap());

        let desktop = &clients[1];

        assert_eq!(desktop.client_id.as_str(), "canopy-desktop");
        assert_eq!(desktop.name.as_deref(), Some("Canopy Desktop"));
        assert_eq!(desktop.redirect_uris, ["http://127.0.0.1:49152/callback"]);

        let mobile = &clients[2];

        assert_eq!(mobile.client_id.as_str(), "canopy-mobile");
        assert_eq!(mobile.name.as_deref(), Some("Canopy Mobile"));
        assert_eq!(mobile.redirect_uris, ["canopy://callback"]);
    }
}

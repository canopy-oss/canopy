use canopy_protocol::{ApiScope, CLI_CLIENT_ID};
use oauth_as::{Client, ClientAuth, ClientId, GrantType, ScopeSet};

pub(crate) const NAME: &str = "Canopy CLI";

/// Public OAuth client with a loopback callback and read-only default access.
pub fn cli_client() -> anyhow::Result<Client> {
    Ok(Client {
        client_id: ClientId::new(CLI_CLIENT_ID),
        auth: ClientAuth::Public,
        name: Some(NAME.to_owned()),
        redirect_uris: vec!["http://127.0.0.1:49152/callback".into()],
        grant_types: vec![GrantType::AuthorizationCode, GrantType::RefreshToken],
        allowed_scopes: ScopeSet::from_tokens(ApiScope::ALL)?,
        default_scopes: ScopeSet::from_tokens([ApiScope::Read])?,
        registration: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_client_has_a_public_loopback_registration() {
        let client = cli_client().unwrap();

        assert_eq!(client.client_id.as_str(), "canopy-cli");
        assert_eq!(client.auth, ClientAuth::Public);
        assert_eq!(client.redirect_uris, ["http://127.0.0.1:49152/callback"]);

        assert_eq!(
            client.grant_types,
            [GrantType::AuthorizationCode, GrantType::RefreshToken]
        );

        assert_eq!(
            client.allowed_scopes,
            ScopeSet::parse("api:read api:write api:admin:read api:admin:write").unwrap()
        );

        assert_eq!(client.default_scopes, ScopeSet::parse("api:read").unwrap());
    }
}

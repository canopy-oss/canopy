use anyhow::Context;
use keyring::Entry;

use super::{CredentialStore, CredentialStoreError, Credentials, storage_key};
use crate::services::auth::{ProfileName, ServerOrigin};

const DEFAULT_KEYRING_SERVICE: &str = "canopy";

/// OS keyring-backed [`CredentialStore`] (Apple Keychain, Windows Credential Manager, Linux Secret Service).
pub struct KeyringCredentialStore {
    service: String,
}

impl KeyringCredentialStore {
    pub fn for_service(service: impl Into<String>) -> Self {
        Self {
            service: service.into(),
        }
    }

    fn entry(&self, account: &ProfileName, origin: &ServerOrigin) -> anyhow::Result<Entry> {
        Ok(Entry::new(&self.service, &storage_key(account, origin))?)
    }
}

impl Default for KeyringCredentialStore {
    fn default() -> Self {
        Self::for_service(DEFAULT_KEYRING_SERVICE)
    }
}

impl CredentialStore for KeyringCredentialStore {
    fn load(
        &self,
        account: &ProfileName,
        origin: &ServerOrigin,
    ) -> Result<Credentials, CredentialStoreError> {
        let secret = match self.entry(account, origin)?.get_password() {
            Err(keyring::Error::NoEntry) => return Err(CredentialStoreError::Missing),
            result => result.context("read keyring")?,
        };

        Ok(serde_json::from_str(&secret).context("invalid saved credentials")?)
    }

    fn save(
        &self,
        account: &ProfileName,
        origin: &ServerOrigin,
        credentials: &Credentials,
    ) -> Result<(), CredentialStoreError> {
        let secret = serde_json::to_string(credentials).context("serialize credentials")?;

        self.entry(account, origin)?
            .set_password(&secret)
            .context("write keyring")?;

        Ok(())
    }

    fn clear(
        &self,
        account: &ProfileName,
        origin: &ServerOrigin,
    ) -> Result<(), CredentialStoreError> {
        self.entry(account, origin)?
            .delete_credential()
            .context("delete credentials")?;

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_distinguish_servers_and_accounts() {
        let work = "work".parse().unwrap();
        let home = "home".parse().unwrap();
        let first = "https://example.com".parse().unwrap();
        let second = "https://example.org".parse().unwrap();

        assert_ne!(storage_key(&work, &first), storage_key(&home, &first));
        assert_ne!(storage_key(&work, &first), storage_key(&work, &second));
    }
}

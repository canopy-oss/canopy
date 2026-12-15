use anyhow::Context;
use keyring::Entry;

use super::{CredentialError as Error, CredentialStore, Credentials, ProfileName, ServerOrigin};

pub struct SystemCredentials;

fn account(name: &ProfileName, origin: &ServerOrigin) -> String {
    format!("{name}@{}", origin.as_str())
}

fn entry(name: &ProfileName, origin: &ServerOrigin) -> anyhow::Result<Entry> {
    Ok(Entry::new("canopy-cli", &account(name, origin))?)
}

impl CredentialStore for SystemCredentials {
    fn load(&self, name: &ProfileName, origin: &ServerOrigin) -> Result<Credentials, Error> {
        let secret = match entry(name, origin)?.get_password() {
            Err(keyring::Error::NoEntry) => return Err(Error::Missing),
            result => result.context("read keyring")?,
        };

        Ok(serde_json::from_str(&secret).context("invalid saved credentials")?)
    }

    fn save(
        &self,
        name: &ProfileName,
        origin: &ServerOrigin,
        credentials: &Credentials,
    ) -> Result<(), Error> {
        let secret = serde_json::to_string(credentials).context("serialize credentials")?;

        entry(name, origin)?
            .set_password(&secret)
            .context("write keyring")?;

        Ok(())
    }

    fn clear(&self, name: &ProfileName, origin: &ServerOrigin) -> Result<(), Error> {
        entry(name, origin)?
            .delete_credential()
            .context("delete credentials")?;

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accounts_distinguish_servers_and_profiles() {
        let work = "work".parse().unwrap();
        let home = "home".parse().unwrap();
        let first = "https://example.com".parse().unwrap();
        let second = "https://example.org".parse().unwrap();

        assert_ne!(account(&work, &first), account(&home, &first));

        assert_ne!(account(&work, &first), account(&work, &second));
    }
}

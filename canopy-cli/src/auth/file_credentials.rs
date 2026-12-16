use std::{
    collections::BTreeMap,
    fs,
    io::Write,
    path::{Path, PathBuf},
};

use anyhow::Context;

use super::{
    CredentialError as Error, CredentialStore, Credentials, ProfileName, ServerOrigin,
    config::FileProfiles,
};

const CREDENTIALS_FILE: &str = "credentials.json";

/// File-backed credential store using owner-only permissions in the CLI config directory.
pub struct FileCredentials {
    directory: Option<PathBuf>,
}

impl FileCredentials {
    pub fn new(directory: Option<PathBuf>) -> Self {
        Self { directory }
    }

    fn directory(&self) -> Result<&Path, Error> {
        Ok(self
            .directory
            .as_deref()
            .filter(|p| !p.as_os_str().is_empty())
            .context("missing CLI configuration directory")?)
    }

    fn read_all(&self) -> Result<BTreeMap<String, serde_json::Value>, Error> {
        let path = self.directory()?.join(CREDENTIALS_FILE);

        let data = match fs::read_to_string(&path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(BTreeMap::new());
            }
            result => result.with_context(|| format!("read {}", path.display()))?,
        };

        Ok(serde_json::from_str(&data).context("invalid saved credentials")?)
    }

    fn write_all(&self, entries: &BTreeMap<String, serde_json::Value>) -> Result<(), Error> {
        let dir = self.directory()?;

        fs::create_dir_all(dir).context("create CLI configuration directory")?;

        let data = serde_json::to_string_pretty(entries).context("serialize credentials")?;

        let mut temp = tempfile::NamedTempFile::new_in(dir)
            .context("create temporary CLI credentials file")?;

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;

            fs::set_permissions(temp.path(), fs::Permissions::from_mode(0o600))
                .context("restrict credentials file permissions")?;
        }

        temp.write_all(data.as_bytes())
            .context("write credentials")?;

        temp.persist(dir.join(CREDENTIALS_FILE))
            .context("replace CLI credentials")?;

        Ok(())
    }
}

impl Default for FileCredentials {
    fn default() -> Self {
        Self::new(FileProfiles::default_directory())
    }
}

fn account(name: &ProfileName, origin: &ServerOrigin) -> String {
    format!("{name}@{}", origin.as_str())
}

impl CredentialStore for FileCredentials {
    fn load(&self, name: &ProfileName, origin: &ServerOrigin) -> Result<Credentials, Error> {
        let mut entries = self.read_all()?;

        let value = entries
            .remove(&account(name, origin))
            .ok_or(Error::Missing)?;

        Ok(serde_json::from_value(value).context("invalid saved credentials")?)
    }

    fn save(
        &self,
        name: &ProfileName,
        origin: &ServerOrigin,
        credentials: &Credentials,
    ) -> Result<(), Error> {
        let mut entries = self.read_all()?;

        let value = serde_json::to_value(credentials).context("serialize credentials")?;

        entries.insert(account(name, origin), value);

        self.write_all(&entries)
    }

    fn clear(&self, name: &ProfileName, origin: &ServerOrigin) -> Result<(), Error> {
        let mut entries = self.read_all()?;

        if entries.remove(&account(name, origin)).is_some() {
            self.write_all(&entries)?;
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, SystemTime};

    use super::*;

    fn sample_credentials(token: &str) -> Credentials {
        Credentials {
            access_token: token.to_owned().try_into().unwrap(),
            refresh_token: format!("refresh-{token}"),
            expires_at: SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000),
        }
    }

    #[test]
    fn saves_loads_overwrites_and_clears_credentials_by_profile_and_origin() {
        let dir = tempfile::tempdir().unwrap();
        let store = FileCredentials::new(Some(dir.path().to_path_buf()));

        let work: ProfileName = "work".parse().unwrap();
        let home: ProfileName = "home".parse().unwrap();
        let origin: ServerOrigin = "https://example.com".parse().unwrap();

        assert!(matches!(store.load(&work, &origin), Err(Error::Missing)));

        store
            .save(&work, &origin, &sample_credentials("tok-1"))
            .unwrap();

        store
            .save(&home, &origin, &sample_credentials("tok-2"))
            .unwrap();

        let loaded = store.load(&work, &origin).unwrap();

        assert_eq!(loaded.refresh_token, "refresh-tok-1");

        store
            .save(&work, &origin, &sample_credentials("tok-3"))
            .unwrap();

        let updated = store.load(&work, &origin).unwrap();

        assert_eq!(updated.refresh_token, "refresh-tok-3");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;

            let mode = fs::metadata(dir.path().join(CREDENTIALS_FILE))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;

            assert_eq!(mode, 0o600);
        }

        store.clear(&work, &origin).unwrap();

        assert!(matches!(store.load(&work, &origin), Err(Error::Missing)));

        assert_eq!(
            store.load(&home, &origin).unwrap().refresh_token,
            "refresh-tok-2"
        );
    }
}

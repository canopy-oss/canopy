use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
};

use anyhow::Context;

use super::{CredentialStore, CredentialStoreError, Credentials, storage_key};
use crate::services::auth::{ProfileName, ServerOrigin};

const CREDENTIALS_FILE: &str = "credentials.json";
const CREDENTIALS_LOCK: &str = "credentials.lock";

/// Cross-process locked, owner-only file-backed [`CredentialStore`].
pub struct FileCredentialStore {
    directory: Option<PathBuf>,
}

impl FileCredentialStore {
    pub fn new(directory: Option<PathBuf>) -> Self {
        Self { directory }
    }

    fn directory(&self) -> Result<&Path, CredentialStoreError> {
        Ok(self
            .directory
            .as_deref()
            .filter(|p| !p.as_os_str().is_empty())
            .context("missing credentials directory")?)
    }

    fn lock_file(&self) -> Result<File, CredentialStoreError> {
        let dir = self.directory()?;

        fs::create_dir_all(dir).context("create credentials directory")?;

        let lock = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(dir.join(CREDENTIALS_LOCK))
            .context("open credentials lock file")?;

        lock.lock().context("acquire credentials lock")?;

        Ok(lock)
    }

    fn read_unlocked(&self) -> Result<BTreeMap<String, serde_json::Value>, CredentialStoreError> {
        let path = self.directory()?.join(CREDENTIALS_FILE);

        let data = match fs::read_to_string(&path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(BTreeMap::new());
            }
            result => result.with_context(|| format!("read {}", path.display()))?,
        };

        Ok(serde_json::from_str(&data).context("invalid saved credentials")?)
    }

    fn write_unlocked(
        &self,
        entries: &BTreeMap<String, serde_json::Value>,
    ) -> Result<(), CredentialStoreError> {
        let dir = self.directory()?;

        fs::create_dir_all(dir).context("create credentials directory")?;

        let data = serde_json::to_string_pretty(entries).context("serialize credentials")?;

        let mut temp =
            tempfile::NamedTempFile::new_in(dir).context("create temporary credentials file")?;

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;

            fs::set_permissions(temp.path(), fs::Permissions::from_mode(0o600))
                .context("restrict credentials file permissions")?;
        }

        temp.write_all(data.as_bytes())
            .context("write credentials")?;

        temp.persist(dir.join(CREDENTIALS_FILE))
            .context("replace credentials file")?;

        Ok(())
    }
}

impl CredentialStore for FileCredentialStore {
    fn load(
        &self,
        profile: &ProfileName,
        origin: &ServerOrigin,
    ) -> Result<Credentials, CredentialStoreError> {
        let _lock = self.lock_file()?;
        let mut entries = self.read_unlocked()?;

        let value = entries
            .remove(&storage_key(profile, origin))
            .ok_or(CredentialStoreError::Missing)?;

        Ok(serde_json::from_value(value).context("invalid saved credentials")?)
    }

    fn save(
        &self,
        profile: &ProfileName,
        origin: &ServerOrigin,
        credentials: &Credentials,
    ) -> Result<(), CredentialStoreError> {
        let _lock = self.lock_file()?;
        let mut entries = self.read_unlocked()?;

        let value = serde_json::to_value(credentials).context("serialize credentials")?;

        entries.insert(storage_key(profile, origin), value);

        self.write_unlocked(&entries)
    }

    fn clear(
        &self,
        profile: &ProfileName,
        origin: &ServerOrigin,
    ) -> Result<(), CredentialStoreError> {
        let _lock = self.lock_file()?;
        let mut entries = self.read_unlocked()?;

        if entries.remove(&storage_key(profile, origin)).is_some() {
            self.write_unlocked(&entries)?;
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
        let store = FileCredentialStore::new(Some(dir.path().to_path_buf()));

        let work: ProfileName = "work".parse().unwrap();
        let home: ProfileName = "home".parse().unwrap();
        let origin: ServerOrigin = "https://example.com".parse().unwrap();

        assert!(matches!(
            store.load(&work, &origin),
            Err(CredentialStoreError::Missing),
        ));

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

        assert!(matches!(
            store.load(&work, &origin),
            Err(CredentialStoreError::Missing),
        ));

        assert_eq!(
            store.load(&home, &origin).unwrap().refresh_token,
            "refresh-tok-2",
        );
    }
}

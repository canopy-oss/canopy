use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
};

use anyhow::Context;

use super::{Profile, ProfileStore, ProfileStoreError};
use crate::services::auth::{ProfileName, ServerOrigin};

const PROFILES_FILE: &str = "profiles.json";
const PROFILES_LOCK: &str = "profiles.lock";

#[derive(Default, serde::Serialize, serde::Deserialize)]
struct StoredProfiles {
    #[serde(default)]
    profiles: BTreeMap<ProfileName, StoredProfile>,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct StoredProfile {
    server: ServerOrigin,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    label: Option<String>,
}

/// Cross-process locked, atomic JSON [`ProfileStore`] stored in a configured directory.
pub struct FileProfileStore {
    directory: Option<PathBuf>,
}

impl FileProfileStore {
    pub fn new(directory: Option<PathBuf>) -> Self {
        Self { directory }
    }

    fn directory(&self) -> Result<&Path, ProfileStoreError> {
        Ok(self
            .directory
            .as_deref()
            .filter(|p| !p.as_os_str().is_empty())
            .context("missing profiles directory")?)
    }

    fn lock_file(&self) -> Result<File, ProfileStoreError> {
        let dir = self.directory()?;

        fs::create_dir_all(dir).context("create profiles directory")?;

        let lock = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(dir.join(PROFILES_LOCK))
            .context("open profiles lock file")?;

        lock.lock().context("acquire profiles lock")?;

        Ok(lock)
    }

    fn read_unlocked(&self) -> Result<StoredProfiles, ProfileStoreError> {
        let path = self.directory()?.join(PROFILES_FILE);

        let data = match fs::read_to_string(&path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(StoredProfiles::default());
            }
            result => result.with_context(|| format!("read {}", path.display()))?,
        };

        Ok(serde_json::from_str(&data).with_context(|| format!("parse {}", path.display()))?)
    }

    fn write_unlocked(&self, stored: &StoredProfiles) -> Result<(), ProfileStoreError> {
        let dir = self.directory()?;

        fs::create_dir_all(dir).context("create profiles directory")?;

        let data = serde_json::to_string_pretty(stored).context("serialize profiles")?;

        let mut temp =
            tempfile::NamedTempFile::new_in(dir).context("create temporary profiles file")?;

        temp.write_all(data.as_bytes()).context("write profiles")?;

        temp.persist(dir.join(PROFILES_FILE))
            .context("replace profiles file")?;

        Ok(())
    }
}

impl ProfileStore for FileProfileStore {
    fn list(&self) -> Result<Vec<Profile>, ProfileStoreError> {
        let _lock = self.lock_file()?;
        let stored = self.read_unlocked()?;

        Ok(stored
            .profiles
            .into_iter()
            .map(|(name, entry)| Profile {
                name,
                server: entry.server,
                label: entry.label,
            })
            .collect())
    }

    fn get(&self, name: &ProfileName) -> Result<Option<Profile>, ProfileStoreError> {
        let _lock = self.lock_file()?;
        let mut stored = self.read_unlocked()?;

        Ok(stored.profiles.remove(name).map(|entry| Profile {
            name: name.clone(),
            server: entry.server,
            label: entry.label,
        }))
    }

    fn upsert(&self, profile: &Profile) -> Result<(), ProfileStoreError> {
        let _lock = self.lock_file()?;
        let mut stored = self.read_unlocked()?;

        stored.profiles.insert(
            profile.name.clone(),
            StoredProfile {
                server: profile.server.clone(),
                label: profile.label.clone(),
            },
        );

        self.write_unlocked(&stored)
    }

    fn remove(&self, name: &ProfileName) -> Result<(), ProfileStoreError> {
        let _lock = self.lock_file()?;
        let mut stored = self.read_unlocked()?;

        if stored.profiles.remove(name).is_some() {
            self.write_unlocked(&stored)?;
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_gets_upserts_and_removes_profiles() {
        let dir = tempfile::tempdir().unwrap();
        let store = FileProfileStore::new(Some(dir.path().to_path_buf()));

        let acme: ProfileName = "acme".parse().unwrap();
        let beta: ProfileName = "beta".parse().unwrap();

        assert!(store.list().unwrap().is_empty());
        assert!(store.get(&acme).unwrap().is_none());

        store
            .upsert(&Profile {
                name: acme.clone(),
                server: "https://acme.canopy.example".parse().unwrap(),
                label: Some("Acme".to_owned()),
            })
            .unwrap();

        store
            .upsert(&Profile {
                name: beta.clone(),
                server: "https://beta.canopy.example".parse().unwrap(),
                label: None,
            })
            .unwrap();

        let listed = store.list().unwrap();

        assert_eq!(listed.len(), 2);
        assert_eq!(
            store.get(&acme).unwrap().unwrap().label.as_deref(),
            Some("Acme")
        );

        store.remove(&acme).unwrap();

        assert!(store.get(&acme).unwrap().is_none());
        assert_eq!(store.list().unwrap().len(), 1);
    }
}

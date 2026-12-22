use serde::{Deserialize, Serialize};

use super::{Profile, ProfileStore, ProfileStoreError};
use crate::services::auth::{ProfileName, ServerOrigin};

const DEFAULT_STORAGE_KEY: &str = "canopy.web.profiles.v1";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredBrowserProfile {
    name: String,
    server: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    label: Option<String>,
}

/// [`ProfileStore`] persisted in the browser's `window.localStorage`.
#[derive(Debug, Clone)]
pub struct BrowserProfileStore {
    storage_key: String,
}

impl Default for BrowserProfileStore {
    fn default() -> Self {
        Self::new(DEFAULT_STORAGE_KEY)
    }
}

impl BrowserProfileStore {
    pub fn new(storage_key: impl Into<String>) -> Self {
        Self {
            storage_key: storage_key.into(),
        }
    }

    fn storage(&self) -> Result<web_sys::Storage, ProfileStoreError> {
        let window = web_sys::window()
            .ok_or_else(|| ProfileStoreError::Storage(anyhow::anyhow!("missing browser window")))?;

        window
            .local_storage()
            .map_err(|_| ProfileStoreError::Storage(anyhow::anyhow!("localStorage unavailable")))?
            .ok_or_else(|| ProfileStoreError::Storage(anyhow::anyhow!("localStorage unavailable")))
    }

    fn load_all(&self) -> Result<Vec<Profile>, ProfileStoreError> {
        let storage = self.storage()?;

        let Some(raw) = storage.get_item(&self.storage_key).map_err(|_| {
            ProfileStoreError::Storage(anyhow::anyhow!("failed reading localStorage"))
        })?
        else {
            return Ok(Vec::new());
        };

        let entries: Vec<StoredBrowserProfile> =
            serde_json::from_str(&raw).map_err(|err| ProfileStoreError::Storage(err.into()))?;

        let mut profiles = Vec::with_capacity(entries.len());

        for entry in entries {
            let Ok(name) = entry.name.parse::<ProfileName>() else {
                continue;
            };

            let Ok(server) = entry.server.parse::<ServerOrigin>() else {
                continue;
            };

            profiles.push(Profile {
                name,
                server,
                label: entry.label,
            });
        }

        Ok(profiles)
    }

    fn save_all(&self, profiles: &[Profile]) -> Result<(), ProfileStoreError> {
        let storage = self.storage()?;

        let entries: Vec<StoredBrowserProfile> = profiles
            .iter()
            .map(|profile| StoredBrowserProfile {
                name: profile.name.to_string(),
                server: profile.server.as_str().to_owned(),
                label: profile.label.clone(),
            })
            .collect();

        let serialized = serde_json::to_string(&entries)
            .map_err(|err| ProfileStoreError::Storage(err.into()))?;

        storage
            .set_item(&self.storage_key, &serialized)
            .map_err(|_| ProfileStoreError::Storage(anyhow::anyhow!("failed writing localStorage")))
    }
}

impl ProfileStore for BrowserProfileStore {
    fn list(&self) -> Result<Vec<Profile>, ProfileStoreError> {
        self.load_all()
    }

    fn get(&self, name: &ProfileName) -> Result<Option<Profile>, ProfileStoreError> {
        Ok(self
            .load_all()?
            .into_iter()
            .find(|profile| profile.name == *name))
    }

    fn upsert(&self, profile: &Profile) -> Result<(), ProfileStoreError> {
        let mut profiles = self.load_all()?;

        if let Some(existing) = profiles.iter_mut().find(|entry| entry.name == profile.name) {
            *existing = profile.clone();
        } else {
            profiles.push(profile.clone());
        }

        self.save_all(&profiles)
    }

    fn remove(&self, name: &ProfileName) -> Result<(), ProfileStoreError> {
        let mut profiles = self.load_all()?;
        profiles.retain(|entry| entry.name != *name);

        self.save_all(&profiles)
    }
}

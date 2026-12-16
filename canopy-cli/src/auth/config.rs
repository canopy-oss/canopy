use std::{
    fs::{self, File},
    io::Write,
    path::PathBuf,
};

use anyhow::Context;

use super::{ConfigError, ProfileStore, Profiles};

pub struct FileProfiles {
    directory: Option<PathBuf>,
}

impl FileProfiles {
    pub fn new(directory: Option<PathBuf>) -> Self {
        Self { directory }
    }

    pub fn default_directory() -> Option<PathBuf> {
        std::env::var_os("CANOPY_CLI_CONFIG_DIR")
            .map(PathBuf::from)
            .or_else(|| dirs::config_dir().map(|path| path.join("canopy").join("cli")))
    }

    fn directory(&self) -> Result<&std::path::Path, ConfigError> {
        Ok(self
            .directory
            .as_deref()
            .filter(|p| !p.as_os_str().is_empty())
            .context("missing CLI configuration directory")?)
    }
}

impl Default for FileProfiles {
    fn default() -> Self {
        Self::new(Self::default_directory())
    }
}

impl ProfileStore for FileProfiles {
    fn lock(&self) -> Result<Box<dyn Send>, ConfigError> {
        let dir = self.directory()?;

        fs::create_dir_all(dir).context("create CLI configuration directory")?;

        let lock = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(dir.join("auth.lock"))
            .context("open profile lock")?;

        lock.lock().context("lock profiles")?;

        Ok(Box::new(lock))
    }

    fn read(&self) -> Result<Profiles, ConfigError> {
        let path = self.directory()?.join("config.toml");

        let data = match fs::read_to_string(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Profiles::default()),
            result => result.with_context(|| format!("read {}", path.display()))?,
        };

        Ok(toml::from_str(&data).with_context(|| format!("parse {}", path.display()))?)
    }

    fn write(&self, profiles: &Profiles) -> Result<(), ConfigError> {
        let dir = self.directory()?;
        let data = toml::to_string_pretty(profiles).context("serialize CLI profiles")?;

        let mut temp =
            tempfile::NamedTempFile::new_in(dir).context("create temporary CLI configuration")?;

        temp.write_all(data.as_bytes())
            .context("write CLI profiles")?;

        temp.persist(dir.join("config.toml"))
            .context("replace CLI configuration")?;

        Ok(())
    }
}

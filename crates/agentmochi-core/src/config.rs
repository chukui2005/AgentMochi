use crate::model::Account;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("无法访问本地配置文件")]
    Io(#[from] io::Error),
    #[error("配置格式无效，请检查字段或从备份恢复")]
    Invalid,
    #[error("不支持此配置版本")]
    Version,
    #[error("配置已存在，未覆盖")]
    Exists,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub schema_version: u32,
    pub refresh_seconds: u32,
    pub accounts: Vec<Account>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            schema_version: 1,
            refresh_seconds: 180,
            accounts: vec![],
        }
    }
}

impl Config {
    pub fn validate(&self) -> Result<(), ConfigError> {
        if self.schema_version != 1 {
            return Err(ConfigError::Version);
        }
        let mut ids = HashSet::new();
        if self.refresh_seconds == 0
            || self.accounts.iter().any(|a| {
                a.id == 0
                    || !ids.insert(a.id)
                    || a.alias.trim().is_empty()
                    || a.alias.chars().any(char::is_control)
            })
        {
            return Err(ConfigError::Invalid);
        }
        Ok(())
    }

    fn parse(bytes: &[u8]) -> Result<Self, ConfigError> {
        let cfg: Self = serde_json::from_slice(bytes).map_err(|_| ConfigError::Invalid)?;
        cfg.validate()?;
        Ok(cfg)
    }
}

/// Write through a temporary file in the same directory. A Windows reader
/// without FILE_SHARE_DELETE can temporarily block the final rename.
pub fn atomic_write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    fs::create_dir_all(parent)?;
    let mut temp = NamedTempFile::new_in(parent)?;
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    #[cfg(windows)]
    for ms in [4, 12, 32, 64, 100] {
        match temp.persist(path) {
            Ok(_) => return Ok(()),
            Err(e) if matches!(e.error.raw_os_error(), Some(5 | 32 | 33)) => {
                temp = e.file;
                std::thread::sleep(std::time::Duration::from_millis(ms));
            }
            Err(e) => return Err(e.error),
        }
    }
    temp.persist(path).map_err(|e| e.error)?;
    Ok(())
}

pub struct ConfigStore {
    root: PathBuf,
}

/// Holds the ordinary config writer lock across a compound local edit.
pub struct ConfigWriter<'a> {
    store: &'a ConfigStore,
    _lock: fs::File,
}

impl ConfigWriter<'_> {
    pub fn init(&self) -> Result<(), ConfigError> {
        if self.store.path().try_exists()? {
            return Err(ConfigError::Exists);
        }
        self.store.replace(&Config::default())
    }

    pub fn update(&self, edit: impl FnOnce(&mut Config)) -> Result<(), ConfigError> {
        let previous = fs::read(self.store.path())?;
        let mut config = Config::parse(&previous)?;
        edit(&mut config);
        config.validate()?;
        atomic_write(&self.store.backup(), &previous)?;
        self.store.replace(&config)
    }
}

impl ConfigStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }
    pub fn path(&self) -> PathBuf {
        self.root.join("config.json")
    }
    fn backup(&self) -> PathBuf {
        self.root.join("config.json.bak")
    }

    pub fn load(&self) -> Result<Config, ConfigError> {
        Config::parse(&fs::read(self.path())?)
    }

    // Serialize all writers, including the read-modify-write interval update.
    fn lock(&self) -> io::Result<fs::File> {
        fs::create_dir_all(&self.root)?;
        let file = fs::File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.root.join("config.lock"))?;
        file.lock()?;
        Ok(file)
    }

    /// Use the guard for writes while holding it; the normal methods acquire the same lock.
    pub fn writer(&self) -> Result<ConfigWriter<'_>, ConfigError> {
        Ok(ConfigWriter {
            store: self,
            _lock: self.lock()?,
        })
    }

    pub fn init(&self) -> Result<(), ConfigError> {
        self.writer()?.init()
    }

    pub fn update(&self, edit: impl FnOnce(&mut Config)) -> Result<(), ConfigError> {
        self.writer()?.update(edit)
    }

    pub fn restore(&self) -> Result<(), ConfigError> {
        let _lock = self.lock()?;
        self.replace(&Config::parse(&fs::read(self.backup())?)?)
    }

    fn replace(&self, config: &Config) -> Result<(), ConfigError> {
        let bytes = serde_json::to_vec_pretty(config).map_err(|_| ConfigError::Invalid)?;
        Ok(atomic_write(&self.path(), &bytes)?)
    }
}

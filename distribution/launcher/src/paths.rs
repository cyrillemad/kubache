use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct DataDirs {
    pub root: PathBuf,
    pub key_file: PathBuf,
    pub installed_file: PathBuf,
    pub gate_cache_file: PathBuf,
    pub staging: PathBuf,
    pub game: PathBuf,
    pub play: PathBuf,
}

impl DataDirs {
    pub fn resolve() -> Result<Self> {
        let base = dirs::data_local_dir().context("no local data directory for this user")?;
        let name = if cfg!(target_os = "linux") { "kubache" } else { "Kubache" };
        Ok(Self::at(&base.join(name)))
    }

    pub fn at(root: &Path) -> Self {
        DataDirs {
            root: root.to_path_buf(),
            key_file: root.join("key"),
            installed_file: root.join("installed.json"),
            gate_cache_file: root.join("gates.json"),
            staging: root.join("staging"),
            game: root.join("game"),
            play: root.join("play"),
        }
    }

    pub fn game_home(&self) -> PathBuf {
        self.game.join("home")
    }

    pub fn game_resources(&self) -> PathBuf {
        self.game.join("resources")
    }

    pub fn game_bin(&self) -> PathBuf {
        self.game.join("bin")
    }
}

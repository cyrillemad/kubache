use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use dist_format::{OwnerKey, S3Config};
use serde::Deserialize;

/// An owner signing key the gate trusts: id and base64 of the 32-byte ed25519 public key.
#[derive(Debug, Clone, Deserialize)]
pub struct OwnerKeyConfig {
    pub id: String,
    pub key: String,
}

/// The part of `gate.toml` the `key` commands need; other fields are ignored.
#[derive(Debug, Clone, Deserialize)]
pub struct KeysConfig {
    pub data_dir: PathBuf,
}

impl KeysConfig {
    pub fn load(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("reading config {}", path.display()))?;
        toml::from_str(&text).with_context(|| format!("parsing config {}", path.display()))
    }

    pub fn keys_db_path(&self) -> PathBuf {
        self.data_dir.join("keys.sqlite")
    }
}

/// `gate.toml`. `Debug` is safe to log: `S3Config` redacts its secret key.
#[derive(Debug, Clone, Deserialize)]
pub struct GateConfig {
    pub api_listen: SocketAddr,
    pub game_listen: SocketAddr,
    pub upstream: SocketAddr,
    pub data_dir: PathBuf,
    pub channel: String,
    pub owner_keys: Vec<OwnerKeyConfig>,
    #[serde(default = "default_presign_ttl")]
    pub presign_ttl_secs: u64,
    pub s3: S3Config,
}

fn default_presign_ttl() -> u64 {
    3600
}

impl GateConfig {
    pub fn load(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("reading config {}", path.display()))?;
        toml::from_str(&text).with_context(|| format!("parsing config {}", path.display()))
    }

    pub fn keys_db_path(&self) -> PathBuf {
        self.data_dir.join("keys.sqlite")
    }

    /// Parsed owner keys for signature verification.
    pub fn owner_keys(&self) -> Result<Vec<OwnerKey>> {
        self.owner_keys
            .iter()
            .map(|k| {
                OwnerKey::from_base64(&k.id, &k.key)
                    .map_err(|e| anyhow::anyhow!("owner key {:?}: {e}", k.id))
            })
            .collect()
    }
}

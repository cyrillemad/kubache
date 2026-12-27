use anyhow::{Context, Result};
use dist_format::S3Config;
use ed25519_dalek::SigningKey;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Serialize, Deserialize)]
pub struct PublishConfig {
    /// File with the raw 32-byte ed25519 secret seed.
    pub signing_key: PathBuf,
    pub key_id: String,
    /// Builds `flip` keeps in the store: the live one and those the channel pointed at just
    /// before it (rollback targets). Default `flip::DEFAULT_KEEP` (3); `flip --keep` overrides.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keep_builds: Option<usize>,
    pub s3: S3Config,
}

impl PublishConfig {
    pub fn load(path: &Path) -> Result<PublishConfig> {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("reading config {}", path.display()))?;
        toml::from_str(&text).with_context(|| format!("parsing config {}", path.display()))
    }

    pub fn default_path() -> Option<PathBuf> {
        dirs::home_dir().map(|h| h.join(".kubache").join("publish.toml"))
    }

    pub fn load_signing_key(&self) -> Result<SigningKey> {
        load_signing_key(&self.signing_key)
    }
}

pub fn load_signing_key(path: &Path) -> Result<SigningKey> {
    let bytes = std::fs::read(path)
        .with_context(|| format!("reading signing key {}", path.display()))?;
    let seed: [u8; 32] = bytes
        .try_into()
        .map_err(|_| anyhow::anyhow!("signing key {} must be exactly 32 bytes", path.display()))?;
    Ok(SigningKey::from_bytes(&seed))
}

impl std::fmt::Debug for PublishConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // `s3` has its own Debug that redacts the secret key.
        f.debug_struct("PublishConfig")
            .field("signing_key", &self.signing_key)
            .field("key_id", &self.key_id)
            .field("keep_builds", &self.keep_builds)
            .field("s3", &self.s3)
            .finish()
    }
}

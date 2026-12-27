use crate::Platform;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelPointer {
    pub format: u32,
    pub channel: String,
    pub platform: Platform,
    pub build: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LauncherRelease {
    pub format: u32,
    pub latest: String,
    pub min: String,
    pub files: BTreeMap<Platform, ReleaseFile>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseFile {
    pub key: String,
    pub sha256: String,
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Gates {
    pub format: u32,
    pub gates: Vec<GateAddr>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GateAddr {
    /// "host:port"
    pub api: String,
    /// "host:port"
    pub game: String,
    /// Hex sha256 of the DER certificate.
    pub cert_sha256: String,
}

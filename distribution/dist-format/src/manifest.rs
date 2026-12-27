use crate::{FormatError, Platform};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub format: u32,
    pub build: String,
    pub platform: Platform,
    pub launch: String,
    pub files: Vec<FileEntry>,
    pub packs: Vec<PackEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileEntry {
    pub path: String,
    pub size: u64,
    /// Hex sha256 of the file contents.
    pub sha256: String,
    pub exec: bool,
    /// Id of the pack holding this file.
    pub pack: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackEntry {
    /// Hex sha256 of the `.tar.zst` bytes.
    pub id: String,
    pub size: u64,
}

fn is_reserved_name(component: &str) -> bool {
    let stem = component.split('.').next().unwrap_or("").to_ascii_uppercase();
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ["COM", "LPT"].iter().any(|p| {
            stem.strip_prefix(p)
                .is_some_and(|n| matches!(n.as_bytes(), [b'1'..=b'9']))
        })
}

fn component_is_safe(c: &str) -> bool {
    !c.is_empty()
        && c != "."
        && c != ".."
        && !c.ends_with('.')
        && !c.ends_with(' ')
        && !is_reserved_name(c)
}

/// Safe `/`-separated relative manifest path.
pub fn path_is_safe(p: &str) -> bool {
    !p.is_empty()
        && !p.starts_with('/')
        && !p.contains('\\')
        && !p.contains(':')
        && !p.chars().any(|c| (c as u32) < 0x20)
        && p.split('/').all(component_is_safe)
}

/// 64 lowercase hex chars.
pub fn is_hex64(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

impl Manifest {
    pub fn validate(&self) -> Result<(), FormatError> {
        if self.format != 1 {
            return Err(FormatError::UnsupportedFormat(self.format));
        }
        let mut packs: HashSet<&str> = HashSet::new();
        for p in &self.packs {
            if !is_hex64(&p.id) {
                return Err(FormatError::BadHash(p.id.clone()));
            }
            if !packs.insert(p.id.as_str()) {
                return Err(FormatError::DuplicatePack(p.id.clone()));
            }
        }
        let mut seen = HashSet::new();
        let mut dirs = HashSet::new();
        for f in &self.files {
            if !path_is_safe(&f.path) {
                return Err(FormatError::UnsafePath(f.path.clone()));
            }
            if !is_hex64(&f.sha256) {
                return Err(FormatError::BadHash(f.sha256.clone()));
            }
            let lower = f.path.to_lowercase();
            if !seen.insert(lower.clone()) {
                return Err(FormatError::DuplicatePath(f.path.clone()));
            }
            // Every proper prefix is a directory; a file cannot also be one.
            for (i, _) in lower.match_indices('/') {
                dirs.insert(lower[..i].to_string());
            }
            if !packs.contains(f.pack.as_str()) {
                return Err(FormatError::DanglingPack {
                    path: f.path.clone(),
                    pack: f.pack.clone(),
                });
            }
        }
        if let Some(clash) = self.files.iter().find(|f| dirs.contains(&f.path.to_lowercase())) {
            return Err(FormatError::DuplicatePath(clash.path.clone()));
        }
        if !self.files.iter().any(|f| f.path == self.launch) {
            return Err(FormatError::DanglingLaunch(self.launch.clone()));
        }
        Ok(())
    }
}

use crate::DataDirs;
use anyhow::{Context, Result, bail};
use dist_format::Platform;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;

pub const FORMAT: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledFile {
    pub size: u64,
    pub sha256: String,
    /// Set while an update is moving files into `game/`: the file may be half-applied,
    /// so the sha256 is never trusted, but the launcher still owns the path.
    #[serde(default, skip_serializing_if = "is_false")]
    pub pending: bool,
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// What the launcher wrote into `game/`.
///
/// Callers must treat any `pending` entry, or a `build` different from the manifest's, as
/// "run `apply`". An interrupted update leaves `build == ""` and `pending` entries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Installed {
    pub format: u32,
    pub build: String,
    pub platform: Platform,
    /// Keys are the manifest's `/`-separated relative paths.
    pub files: BTreeMap<String, InstalledFile>,
}

/// Temp file name, unique per process.
pub fn tmp_name() -> String {
    format!("installed.json.{}.tmp", std::process::id())
}

pub fn load(dirs: &DataDirs) -> Result<Option<Installed>> {
    let text = match std::fs::read_to_string(&dirs.installed_file) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).context("reading installed.json"),
    };
    let inst: Installed = serde_json::from_str(&text).context("parsing installed.json")?;
    if inst.format != FORMAT {
        bail!("installed.json has unsupported format {}", inst.format);
    }
    for (path, f) in &inst.files {
        if !dist_format::path_is_safe(path) {
            bail!("installed.json has unsafe path {path:?}");
        }
        if !dist_format::is_hex64(&f.sha256) {
            bail!("installed.json has bad sha256 for {path:?}");
        }
    }
    Ok(Some(inst))
}

pub fn store(dirs: &DataDirs, installed: &Installed) -> Result<()> {
    store_with(dirs, installed, |tmp, bytes| {
        let mut f = std::fs::File::create(tmp)?;
        f.write_all(bytes)?;
        f.sync_all()
    })
}

/// Like `store`, but `write_tmp` writes the temp file (tests inject a failing one).
pub fn store_with(
    dirs: &DataDirs,
    installed: &Installed,
    write_tmp: impl FnOnce(&Path, &[u8]) -> std::io::Result<()>,
) -> Result<()> {
    if installed.format != FORMAT {
        bail!("refusing to store installed.json with format {}", installed.format);
    }
    std::fs::create_dir_all(&dirs.root).context("creating data directory")?;
    let bytes = serde_json::to_vec_pretty(installed)?;
    let tmp = dirs.root.join(tmp_name());
    if let Err(e) = write_tmp(&tmp, &bytes) {
        // Only remove a regular leftover file, never a directory someone put there.
        if tmp.is_file() {
            let _ = std::fs::remove_file(&tmp);
        }
        return Err(e).context("writing temp installed.json");
    }
    std::fs::rename(&tmp, &dirs.installed_file).context("replacing installed.json")?;
    Ok(())
}

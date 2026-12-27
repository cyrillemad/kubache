use crate::DataDirs;
use anyhow::{Context, Result};
use dist_format::tester_key;
use std::io::{ErrorKind, Write};

/// Saved tester key, normalized. A missing or corrupt file gives `None` (the file is left in place).
pub fn load(dirs: &DataDirs) -> Result<Option<String>> {
    let text = match std::fs::read_to_string(&dirs.key_file) {
        Ok(t) => t,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        // Not valid UTF-8 counts as corrupt.
        Err(e) if e.kind() == ErrorKind::InvalidData => return Ok(None),
        Err(e) => return Err(e).context("reading key file"),
    };
    Ok(tester_key::normalize(&text).ok())
}

pub fn save(dirs: &DataDirs, key: &str) -> Result<()> {
    let normalized = tester_key::normalize(key).map_err(|e| anyhow::anyhow!("{e}"))?;
    std::fs::create_dir_all(&dirs.root).context("creating data directory")?;
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts.open(&dirs.key_file).context("opening key file")?;
    f.write_all(normalized.as_bytes()).context("writing key file")?;
    f.sync_all().context("syncing key file")?;
    Ok(())
}

pub fn clear(dirs: &DataDirs) -> Result<()> {
    match std::fs::remove_file(&dirs.key_file) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e).context("removing key file"),
    }
}

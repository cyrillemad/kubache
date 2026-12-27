//! Launcher self-update: decide by semver, download, verify, (macOS) extract, replace the
//! running binary, restart.
//!
//! The presigned URL is never logged or put into an error message.

use crate::DataDirs;
use crate::update::Fetcher;
use anyhow::{Context, Result, anyhow, bail};
use dist_format::{LauncherRelease, Platform, ReleaseFile, sha256_file};
use semver::Version;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// The only zip entry that is ever read on macOS.
const MAC_ENTRY: &str = "Kubache.app/Contents/MacOS/kubache-launcher";
/// Cap on the decompressed launcher binary.
const MAX_BINARY: u64 = 200 * 1024 * 1024;
/// Env var set on the restarted process: the version the previous process just installed.
/// Removed from the game's environment.
pub const UPDATED_TO_ENV: &str = "KUBACHE_SELF_UPDATED_TO";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SelfUpdate {
    UpToDate,
    Update { version: String, file: ReleaseFile, url: String, required: bool },
}

fn parse(what: &str, s: &str) -> Result<Version> {
    Version::parse(s).map_err(|e| anyhow!("invalid {what} version {s:?}: {e}"))
}

/// `Update` only if `release.latest > current` (never a downgrade); `required` if `current < min`.
pub fn decide(
    current: &str,
    release: &LauncherRelease,
    platform: Platform,
    url: Option<String>,
) -> Result<SelfUpdate> {
    let cur = parse("current", current)?;
    let latest = parse("latest", &release.latest)?;
    let min = parse("minimum", &release.min)?;
    if latest <= cur {
        return Ok(SelfUpdate::UpToDate);
    }
    let file = release
        .files
        .get(&platform)
        .ok_or_else(|| anyhow!("launcher {} has no file for {}", release.latest, platform.as_str()))?
        .clone();
    let url = url.ok_or_else(|| anyhow!("launcher update has no download link"))?;
    Ok(SelfUpdate::Update { version: release.latest.clone(), file, url, required: cur < min })
}

/// Pure part of the restart-loop guard. `installed` is the version the previous process just
/// installed (the env var). Block only if the release still offers that same version: the
/// installed binary is not that version, so updating again would loop. A later, different
/// release is a real update.
pub fn guard_blocks(installed: Option<&str>, update: &SelfUpdate) -> bool {
    match (installed, update) {
        (Some(installed), SelfUpdate::Update { version, .. }) => installed == version,
        _ => false,
    }
}

/// True if the update must NOT be applied (we just installed this very version and still
/// run an older one); the UI shows an error instead.
pub fn loop_guard(update: &SelfUpdate) -> bool {
    guard_blocks(std::env::var(UPDATED_TO_ENV).ok().as_deref(), update)
}

/// Why the launcher cannot replace its own file where it runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocationProblem {
    /// macOS App Translocation: a quarantined app runs from a read-only random mount until
    /// Finder moves it (for example into Applications).
    Translocated,
    /// The folder of the executable is not writable (a read-only volume, Program Files).
    ReadOnly,
}

/// The executable runs from a macOS App Translocation mount.
pub fn is_translocated(exe: &Path) -> bool {
    exe.to_string_lossy().contains("/AppTranslocation/")
}

/// Pure check of where `exe` runs: translocated by path, otherwise a write probe in its
/// folder (self-update writes `<exe>.old` and the new binary there).
pub fn location_problem(exe: &Path) -> Option<LocationProblem> {
    if is_translocated(exe) {
        return Some(LocationProblem::Translocated);
    }
    let dir = exe.parent()?;
    let probe = dir.join(unique(".kubache-write-test"));
    match fs::OpenOptions::new().write(true).create_new(true).open(&probe) {
        Ok(f) => {
            drop(f);
            let _ = fs::remove_file(&probe);
            None
        }
        Err(_) => Some(LocationProblem::ReadOnly),
    }
}

/// `location_problem` for the running executable.
pub fn current_location_problem() -> Option<LocationProblem> {
    std::env::current_exe().ok().and_then(|exe| location_problem(&exe))
}

/// Best-effort removal of `<exe>.old` left by a previous update.
pub fn cleanup_old() {
    if let Ok(exe) = std::env::current_exe() {
        let _ = fs::remove_file(old_path(&exe));
    }
}

fn old_path(exe: &Path) -> PathBuf {
    let mut s = exe.as_os_str().to_owned();
    s.push(".old");
    PathBuf::from(s)
}

pub fn extract_binary(downloaded: &Path, platform: Platform, out: &Path) -> Result<()> {
    extract_binary_capped(downloaded, platform, out, MAX_BINARY)
}

/// Windows/Linux: copy as is. macOS: read exactly `MAC_ENTRY` from the zip and write it to `out`;
/// entry names are never used as paths, other entries are never read.
pub fn extract_binary_capped(downloaded: &Path, platform: Platform, out: &Path, cap: u64) -> Result<()> {
    if platform != Platform::MacosArm64 {
        fs::copy(downloaded, out).context("copying the launcher binary")?;
        return Ok(());
    }
    let res = extract_mac(downloaded, out, cap);
    if res.is_err() {
        let _ = fs::remove_file(out);
    }
    res
}

fn extract_mac(downloaded: &Path, out: &Path, cap: u64) -> Result<()> {
    let file = fs::File::open(downloaded).context("opening the launcher archive")?;
    let mut zip = zip::ZipArchive::new(file).context("reading the launcher archive")?;
    let entry = zip.by_name(MAC_ENTRY).map_err(|_| anyhow!("launcher archive has no {MAC_ENTRY}"))?;
    if entry.size() > cap {
        bail!("launcher binary in the archive is too large");
    }
    let mut dst = fs::File::create(out).context("creating the launcher binary")?;
    let written = io::copy(&mut entry.take(cap + 1), &mut dst).context("extracting the launcher binary")?;
    if written > cap {
        bail!("launcher binary in the archive is too large");
    }
    Ok(())
}

fn unique(prefix: &str) -> String {
    static N: AtomicU64 = AtomicU64::new(0);
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{prefix}-{}-{t}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed))
}

/// Downloads into a unique file under `dirs.staging`, checks size and sha256 against the signed
/// release file, extracts on macOS, and returns the path of the new binary (in staging).
pub async fn download_and_verify(
    update: &SelfUpdate,
    fetcher: &dyn Fetcher,
    dirs: &DataDirs,
    platform: Platform,
) -> Result<PathBuf> {
    let SelfUpdate::Update { file, url, .. } = update else {
        bail!("no update to download");
    };
    fs::create_dir_all(&dirs.staging).context("creating the staging directory")?;
    let downloaded = dirs.staging.join(unique("launcher-dl"));
    let binary = dirs.staging.join(unique("launcher-bin"));
    let res = download_inner(file, url, fetcher, &downloaded, &binary, platform).await;
    let _ = fs::remove_file(&downloaded);
    match res {
        Ok(()) => Ok(binary),
        Err(e) => {
            let _ = fs::remove_file(&binary);
            Err(e)
        }
    }
}

async fn download_inner(
    file: &ReleaseFile,
    url: &str,
    fetcher: &dyn Fetcher,
    downloaded: &Path,
    binary: &Path,
    platform: Platform,
) -> Result<()> {
    fetcher.fetch(url, downloaded, &|_| {}).await.context("downloading the launcher update")?;
    let (sha, size) = sha256_file(downloaded).context("hashing the launcher update")?;
    if size != file.size {
        bail!("launcher update has the wrong size ({size} instead of {})", file.size);
    }
    if !sha.eq_ignore_ascii_case(&file.sha256) {
        bail!("launcher update failed the hash check");
    }
    extract_binary(downloaded, platform, binary)
}

/// Replaces the running executable with `new` (keeping a copy as `<exe>.old`) and restarts the
/// launcher with the same arguments, telling it which version was installed. Not unit-tested:
/// checked by hand in Task 17.
pub fn replace_and_restart(new: &Path, installed_version: &str) -> Result<std::convert::Infallible> {
    let exe = std::env::current_exe().context("locating the running launcher")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(new, fs::Permissions::from_mode(0o755)).context("making the update executable")?;
    }
    fs::copy(&exe, old_path(&exe)).context("keeping the previous launcher as .old")?;
    self_replace::self_replace(new).context("replacing the launcher")?;
    let _ = fs::remove_file(new);
    std::process::Command::new(&exe)
        .args(std::env::args_os().skip(1))
        .env(UPDATED_TO_ENV, installed_version)
        .spawn()
        .context("restarting the launcher")?;
    std::process::exit(0);
}

/// Downloads, verifies, replaces and restarts. Returns only on error.
pub async fn apply(update: SelfUpdate, fetcher: &dyn Fetcher, dirs: &DataDirs) -> Result<()> {
    let SelfUpdate::Update { version, .. } = &update else {
        bail!("no update to apply");
    };
    let version = version.clone();
    let new = download_and_verify(&update, fetcher, dirs, Platform::current()).await?;
    replace_and_restart(&new, &version).map(|_| ())
}

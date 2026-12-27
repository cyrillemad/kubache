//! File-level game update: plan, download packs, verify, stage, move into `game/`,
//! record `installed.json`.
//!
//! Safety rules this module keeps:
//! - Nothing in `game/` is touched until every pack is downloaded, hash-checked, extracted
//!   into a fresh staging directory and every wanted file is checked again.
//! - The launcher deletes only paths that `installed.json` says it wrote and the new manifest
//!   no longer lists, only with `remove_file`, and never follows a directory or symlink.
//! - Right before the first move into `game/`, an intermediate `installed.json` marks every
//!   touched path `pending`, so an interrupted update is finished by the next run.
//!
//! Resuming: a pack whose bytes passed the hash check is kept as `staging/packs/<id>` until
//! an update succeeds, so a failed or interrupted run never downloads it again. A failing pack
//! lets the packs already downloading finish (and be kept). `plan` hashes any disk file whose
//! size matches, so files already moved by an interrupted run are not downloaded again.

use crate::DataDirs;
use crate::installed::{self, Installed, InstalledFile};
use anyhow::{Result, anyhow};
use async_trait::async_trait;
use dist_format::{FileEntry, Manifest, PackEntry, path_is_safe, read_pack, sha256_file, sha256_hex};
use futures_util::stream::{self, StreamExt};
use std::cell::Cell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::Duration;

/// Free space kept in reserve on top of the download and the installed size.
const SPACE_MARGIN: u64 = 64 * 1024 * 1024;
/// Packs downloaded at the same time.
const PARALLEL_PACKS: usize = 4;

#[derive(Debug, Clone)]
pub struct UpdatePlan {
    /// Packs to download, with their presigned URLs.
    pub packs: Vec<(PackEntry, String)>,
    /// Files to (re)write into `game/`.
    pub write: Vec<FileEntry>,
    /// Paths the launcher owns that the new manifest dropped.
    pub delete: Vec<String>,
    pub download_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Progress {
    Downloading { done: u64, total: u64 },
    Applying { done: usize, total: usize },
    /// A path scheduled for deletion is now a directory or a symlink: left alone.
    Skipped { path: String },
}

#[derive(Debug, thiserror::Error)]
pub enum UpdateError {
    #[error("not enough disk space: need {need} bytes, have {have}")]
    NoSpace { need: u64, have: u64 },
    #[error("bad pack: {0}")]
    BadPack(String),
    #[error("bad file: {0}")]
    BadFile(String),
    #[error("file is in use by another program: {}", .0.display())]
    Locked(PathBuf),
    #[error("network error: {0}")]
    Network(String),
    /// A presigned download link was refused (expired): the session must be renewed.
    #[error("download link expired")]
    LinkExpired,
    #[error("i/o error: {0}")]
    Io(String),
}

fn io_err(what: &str, e: impl std::fmt::Display) -> UpdateError {
    UpdateError::Io(format!("{what}: {e}"))
}

/// Moving or deleting failed because someone else holds the file: `PermissionDenied`, or on
/// Windows a sharing (32) or lock (33) violation.
fn is_locked(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::PermissionDenied
        || (cfg!(windows) && matches!(e.raw_os_error(), Some(32 | 33)))
}

/// The path cannot exist: it is missing, or a parent component is not a directory (an owned
/// `foo/bar` after `foo` became a file). Windows reports the latter as 3 or 267.
fn is_absent(e: &io::Error) -> bool {
    matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory)
        || (cfg!(windows) && matches!(e.raw_os_error(), Some(3 | 267)))
}

fn path_err(path: &Path, e: io::Error) -> UpdateError {
    if is_locked(&e) {
        UpdateError::Locked(path.to_path_buf())
    } else {
        UpdateError::Io(format!("{}: {e}", path.display()))
    }
}

// ---------------------------------------------------------------- fetching

/// A fetcher error caused by the local disk, not the network. `apply` maps it to `Io`.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct LocalIo(pub String);

/// A fetcher error: the server refused the link (HTTP 403, a presigned URL that expired).
/// Retrying the same URL cannot help; `apply` maps it to `UpdateError::LinkExpired`.
#[derive(Debug, thiserror::Error)]
#[error("download link refused (HTTP 403), probably expired")]
pub struct LinkExpired;

/// Pauses between download attempts: exponential, about a minute in total, so a Wi-Fi drop
/// of a few tens of seconds does not fail the update.
pub const RETRY_DELAYS: [Duration; 6] = [
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(4),
    Duration::from_secs(8),
    Duration::from_secs(16),
    Duration::from_secs(30),
];

/// A fetcher error: the download is (or announced itself as) larger than the caller allows.
/// Not retried.
#[derive(Debug, thiserror::Error)]
#[error("download is larger than allowed")]
pub struct TooLarge;

#[async_trait(?Send)]
pub trait Fetcher: Send + Sync {
    /// Downloads `url` into `dest`. `progress` receives the number of bytes received since
    /// the previous call; across retries it never reports the same byte twice.
    async fn fetch(&self, url: &str, dest: &Path, progress: &dyn Fn(u64)) -> Result<()>;

    /// `fetch` of at most `limit` bytes; fails with `TooLarge` otherwise. `HttpFetcher` refuses
    /// a larger announced length before the body and stops as soon as more arrives; this
    /// default (for test fetchers) checks the finished file.
    async fn fetch_limited(&self, url: &str, dest: &Path, limit: u64, progress: &dyn Fn(u64)) -> Result<()> {
        self.fetch(url, dest, progress).await?;
        let len = std::fs::metadata(dest).map_err(|e| LocalIo(format!("reading {}: {e}", dest.display())))?.len();
        if len > limit {
            return Err(anyhow::Error::new(TooLarge));
        }
        Ok(())
    }
}

pub struct HttpFetcher {
    client: reqwest::Client,
    /// Pause before each retry; `len()` is the number of retries.
    delays: Vec<Duration>,
}

impl HttpFetcher {
    /// One attempt plus a retry after each of `RETRY_DELAYS`.
    pub fn new() -> Result<Self> {
        Self::with_delays(RETRY_DELAYS.to_vec())
    }

    pub fn with_delays(delays: Vec<Duration>) -> Result<Self> {
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(15))
            .read_timeout(Duration::from_secs(30))
            .build()
            .map_err(|e| anyhow::Error::new(e.without_url()).context("building the http client"))?;
        Ok(HttpFetcher { client, delays })
    }

    async fn once(
        &self,
        url: &str,
        dest: &Path,
        limit: Option<u64>,
        reported: &mut u64,
        progress: &dyn Fn(u64),
    ) -> std::result::Result<(), (bool, anyhow::Error)> {
        // Errors never carry the URL: presigned links must not reach logs or the UI.
        let net = |e: reqwest::Error| (true, anyhow::Error::new(e.without_url()));
        let local = |e: io::Error| {
            (false, anyhow::Error::new(LocalIo(format!("writing {}: {e}", dest.display()))))
        };
        let too_large = || (false, anyhow::Error::new(TooLarge));
        let mut resp = self.client.get(url).send().await.map_err(net)?;
        let status = resp.status();
        if status.as_u16() == 403 {
            return Err((false, anyhow::Error::new(LinkExpired)));
        }
        if !status.is_success() {
            let retry = status.is_server_error() || status.as_u16() == 429 || status.as_u16() == 408;
            return Err((retry, anyhow!("download failed: HTTP {status}")));
        }
        if let (Some(limit), Some(len)) = (limit, resp.content_length())
            && len > limit
        {
            return Err(too_large());
        }
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent).map_err(local)?;
        }
        let mut file = std::fs::File::create(dest).map_err(local)?;
        let mut got = 0u64;
        while let Some(chunk) = resp.chunk().await.map_err(net)? {
            if limit.is_some_and(|l| got + chunk.len() as u64 > l) {
                return Err(too_large());
            }
            file.write_all(&chunk).map_err(local)?;
            got += chunk.len() as u64;
            if got > *reported {
                progress(got - *reported);
                *reported = got;
            }
        }
        file.sync_all().map_err(local)?;
        Ok(())
    }
}

#[async_trait(?Send)]
impl Fetcher for HttpFetcher {
    async fn fetch(&self, url: &str, dest: &Path, progress: &dyn Fn(u64)) -> Result<()> {
        self.fetch_with(url, dest, None, progress).await
    }

    async fn fetch_limited(&self, url: &str, dest: &Path, limit: u64, progress: &dyn Fn(u64)) -> Result<()> {
        self.fetch_with(url, dest, Some(limit), progress).await
    }
}

impl HttpFetcher {
    /// One attempt plus the retries; `limit` caps the body (`TooLarge`, not retried).
    async fn fetch_with(&self, url: &str, dest: &Path, limit: Option<u64>, progress: &dyn Fn(u64)) -> Result<()> {
        let mut reported = 0u64;
        let mut last = anyhow!("download failed");
        for attempt in 0..=self.delays.len() {
            if attempt > 0 {
                tokio::time::sleep(self.delays[attempt - 1]).await;
            }
            match self.once(url, dest, limit, &mut reported, progress).await {
                Ok(()) => return Ok(()),
                Err((retry, e)) => {
                    last = e;
                    if !retry {
                        break;
                    }
                }
            }
        }
        Err(last)
    }
}

// ---------------------------------------------------------------- file system seam

/// File system operations that tests replace to inject failures.
pub trait FsOps {
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()>;
    fn available_space(&self, path: &Path) -> io::Result<u64>;
    /// Removes a single file. Never a directory.
    fn remove_file(&self, path: &Path) -> io::Result<()> {
        std::fs::remove_file(path)
    }
}

pub struct RealFs;

impl FsOps for RealFs {
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        std::fs::rename(from, to)
    }
    fn available_space(&self, path: &Path) -> io::Result<u64> {
        fs4::available_space(path)
    }
}

// ---------------------------------------------------------------- plan

/// Joins a `/`-separated manifest path under `base`. Callers check `path_is_safe` first.
fn join_rel(base: &Path, rel: &str) -> PathBuf {
    rel.split('/').fold(base.to_path_buf(), |p, c| p.join(c))
}

fn file_is_current(f: &FileEntry, rec: Option<&InstalledFile>, game: &Path, full_check: bool) -> bool {
    let path = join_rel(game, &f.path);
    // symlink_metadata: a symlink or directory in the place of a file is never "current".
    let Ok(md) = std::fs::symlink_metadata(&path) else { return false };
    if !md.is_file() || md.len() != f.size {
        return false;
    }
    if !full_check && rec.is_some_and(|r| !r.pending && r.size == f.size && r.sha256 == f.sha256) {
        return true;
    }
    // Not trusted from the record (pending, unrecorded, another hash, or a full check): the
    // content decides. A file an interrupted update already moved in is not downloaded again.
    sha256_file(&path).is_ok_and(|(h, _)| h == f.sha256)
}

/// Compares the manifest with `installed.json` and the disk.
///
/// Fast check: the file is recorded with the same sha256, is not `pending`, and has the
/// manifest size on disk. Otherwise, and always with `full_check`, a disk file of the
/// manifest size is hashed; only a missing or different file is written.
pub fn plan(
    manifest: &Manifest,
    urls: &HashMap<String, String>,
    installed: Option<&Installed>,
    game: &Path,
    full_check: bool,
) -> Result<UpdatePlan> {
    manifest.validate().map_err(|e| anyhow!("invalid manifest: {e}"))?;

    let write: Vec<FileEntry> = manifest
        .files
        .iter()
        .filter(|f| {
            let rec = installed.and_then(|i| i.files.get(&f.path));
            !file_is_current(f, rec, game, full_check)
        })
        .cloned()
        .collect();

    let needed: HashSet<&str> = write.iter().map(|f| f.pack.as_str()).collect();
    let mut packs = Vec::new();
    let mut download_bytes = 0u64;
    for p in manifest.packs.iter().filter(|p| needed.contains(p.id.as_str())) {
        let url = urls.get(&p.id).ok_or_else(|| anyhow!("no download link for pack {}", p.id))?;
        download_bytes += p.size;
        packs.push((p.clone(), url.clone()));
    }

    // Case-insensitive: on Windows `Bin/A` and `bin/a` are the same file, which the new
    // manifest still lists.
    let kept: HashSet<String> = manifest.files.iter().map(|f| f.path.to_lowercase()).collect();
    let delete: Vec<String> = installed
        .map(|i| i.files.keys().filter(|p| !kept.contains(&p.to_lowercase())).cloned().collect())
        .unwrap_or_default();

    Ok(UpdatePlan { packs, write, delete, download_bytes })
}

// ---------------------------------------------------------------- apply

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> T + Send + 'static,
) -> std::result::Result<T, UpdateError> {
    tokio::task::spawn_blocking(f).await.map_err(|e| io_err("worker thread", e))
}

fn clear_dir(dir: &Path) -> io::Result<()> {
    match std::fs::remove_dir_all(dir) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Checks the downloaded pack, keeps it as `kept` for later runs, extracts the wanted files
/// into a fresh directory and verifies each of them. A pack that fails its hash is deleted,
/// never kept. Runs on a blocking thread.
fn verify_and_extract(
    pack: &PackEntry,
    wanted: &[FileEntry],
    downloaded: &Path,
    kept: &Path,
    out: &Path,
) -> std::result::Result<(), UpdateError> {
    let bytes = std::fs::read(downloaded).map_err(|e| io_err("reading downloaded pack", e))?;
    if bytes.len() as u64 != pack.size || sha256_hex(&bytes) != pack.id {
        let _ = std::fs::remove_file(downloaded);
        return Err(UpdateError::BadPack(format!("pack {} does not match its hash", pack.id)));
    }
    if downloaded != kept {
        std::fs::rename(downloaded, kept).map_err(|e| io_err("keeping the downloaded pack", e))?;
    }
    let delay = EXTRACT_DELAY_MS.load(Ordering::Relaxed);
    if delay > 0 {
        std::thread::sleep(Duration::from_millis(delay));
    }
    clear_dir(out).map_err(|e| io_err("clearing staging", e))?;
    std::fs::create_dir_all(out).map_err(|e| io_err("creating staging", e))?;
    let want: HashSet<String> = wanted.iter().map(|f| f.path.clone()).collect();
    read_pack(&bytes, &want, out).map_err(|e| UpdateError::BadPack(format!("pack {}: {e}", pack.id)))?;
    drop(bytes);
    // read_pack silently skips wanted paths missing from the pack: check every one.
    for f in wanted {
        let p = join_rel(out, &f.path);
        match std::fs::symlink_metadata(&p) {
            Ok(md) if md.is_file() => {}
            _ => return Err(UpdateError::BadPack(format!("pack {} lacks {}", pack.id, f.path))),
        }
        let (hash, len) = sha256_file(&p).map_err(|e| io_err("hashing staged file", e))?;
        if len != f.size || hash != f.sha256 {
            return Err(UpdateError::BadFile(format!("{} does not match the manifest", f.path)));
        }
        #[cfg(unix)]
        if f.exec {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755))
                .map_err(|e| io_err("setting exec bit", e))?;
        }
    }
    Ok(())
}

/// A pack kept by an earlier run is reused only if its bytes still match; otherwise it is
/// deleted and downloaded again.
fn kept_is_valid(kept: &Path, pack: &PackEntry) -> bool {
    match std::fs::symlink_metadata(kept) {
        Ok(md) if md.is_file() && md.len() == pack.size => {}
        Ok(_) => {
            let _ = std::fs::remove_file(kept);
            return false;
        }
        Err(_) => return false,
    }
    if sha256_file(kept).is_ok_and(|(h, _)| h == pack.id) {
        return true;
    }
    let _ = std::fs::remove_file(kept);
    false
}

/// Runs `f` on a blocking thread, counted in `active` from before the spawn until the thread
/// ends (even if the awaiting future is dropped): `apply` waits for the count to reach zero.
async fn counted<T: Send + 'static>(
    active: &Arc<AtomicUsize>,
    f: impl FnOnce() -> T + Send + 'static,
) -> std::result::Result<T, UpdateError> {
    active.fetch_add(1, Ordering::SeqCst);
    let guard = ActiveGuard(active.clone());
    blocking(move || {
        let _guard = guard;
        f()
    })
    .await
}

fn fetch_error(e: anyhow::Error) -> UpdateError {
    if let Some(l) = e.downcast_ref::<LocalIo>() {
        UpdateError::Io(l.0.clone())
    } else if e.downcast_ref::<LinkExpired>().is_some() {
        UpdateError::LinkExpired
    } else {
        UpdateError::Network(format!("{e:#}"))
    }
}

#[allow(clippy::too_many_arguments)]
async fn fetch_and_stage(
    pack: &PackEntry,
    url: &str,
    wanted: Vec<FileEntry>,
    staging: &Path,
    run: &Path,
    fetcher: &dyn Fetcher,
    report: &dyn Fn(u64),
    active: &Arc<AtomicUsize>,
) -> std::result::Result<(), UpdateError> {
    let kept = staging.join("packs").join(&pack.id);
    let reuse = {
        let (kept, pack) = (kept.clone(), pack.clone());
        counted(active, move || kept_is_valid(&kept, &pack)).await?
    };
    let source = if reuse {
        report(pack.size);
        kept.clone()
    } else {
        let part = staging.join("packs").join(format!("{}.part", pack.id));
        fetcher.fetch(url, &part, report).await.map_err(fetch_error)?;
        part
    };
    let out = run.join("x").join(&pack.id);
    let pack = pack.clone();
    counted(active, move || verify_and_extract(&pack, &wanted, &source, &kept, &out)).await?
}

/// Empties staging except `packs/`, and in `packs/` keeps only complete packs this plan
/// needs (no `.part` leftovers, nothing from older builds).
fn prepare_staging(staging: &Path, needed: &HashSet<&str>) -> io::Result<()> {
    let remove = |e: &std::fs::DirEntry| -> io::Result<()> {
        if e.file_type()?.is_dir() { clear_dir(&e.path()) } else { std::fs::remove_file(e.path()) }
    };
    match std::fs::read_dir(staging) {
        Ok(rd) => {
            for e in rd {
                let e = e?;
                if e.file_name() == "packs" && e.file_type()?.is_dir() {
                    continue;
                }
                remove(&e)?;
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let packs = staging.join("packs");
    std::fs::create_dir_all(&packs)?;
    for e in std::fs::read_dir(&packs)? {
        let e = e?;
        let wanted = e.file_type()?.is_file() && e.file_name().to_str().is_some_and(|n| needed.contains(n));
        if !wanted {
            remove(&e)?;
        }
    }
    Ok(())
}

struct ActiveGuard(Arc<AtomicUsize>);

impl Drop for ActiveGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Test hook: milliseconds a pack extraction sleeps after its hash check passed.
#[doc(hidden)]
pub static EXTRACT_DELAY_MS: AtomicU64 = AtomicU64::new(0);

pub async fn apply(
    plan: UpdatePlan,
    manifest: &Manifest,
    dirs: &DataDirs,
    fetcher: &dyn Fetcher,
    fs: &dyn FsOps,
    progress: &dyn Fn(Progress),
) -> std::result::Result<Installed, UpdateError> {
    // Each run stages in its own directory, so a blocking extraction still running after a
    // failed run cannot collide with a retry.
    static RUN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let run = dirs.staging.join(format!(
        "{:x}-{:x}-{}",
        nanos,
        std::process::id(),
        RUN.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let active = Arc::new(AtomicUsize::new(0));
    let result = apply_inner(plan, manifest, dirs, &run, fetcher, fs, progress, &active).await;
    // After an error some extractions may still be running on blocking threads: wait for all
    // of them, so nothing outlives `apply` and recreates staging files.
    while active.load(Ordering::SeqCst) > 0 {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    // Best effort, also after an error. Verified packs stay for the next run unless this one
    // succeeded.
    let _ = clear_dir(&run);
    if result.is_ok() {
        let _ = clear_dir(&dirs.staging.join("packs"));
    }
    let _ = std::fs::remove_dir(&dirs.staging);
    result
}

/// `apply`, and if a download link was refused (expired), asks `refresh` once for new links
/// to the same packs and runs again. Packs finished in the first run are not downloaded
/// again. `refresh` must return links for the same manifest.
pub async fn apply_refreshing<F, Fut>(
    plan: UpdatePlan,
    manifest: &Manifest,
    dirs: &DataDirs,
    fetcher: &dyn Fetcher,
    fs: &dyn FsOps,
    progress: &dyn Fn(Progress),
    refresh: F,
) -> std::result::Result<Installed, UpdateError>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = std::result::Result<HashMap<String, String>, UpdateError>>,
{
    let mut again = plan.clone();
    match apply(plan, manifest, dirs, fetcher, fs, progress).await {
        Err(UpdateError::LinkExpired) => {}
        other => return other,
    }
    // Links expire only during downloads, before `game/` is touched: the plan still holds.
    let urls = refresh().await?;
    for (pack, url) in &mut again.packs {
        *url = urls
            .get(&pack.id)
            .cloned()
            .ok_or_else(|| UpdateError::Network(format!("no new download link for pack {}", pack.id)))?;
    }
    apply(again, manifest, dirs, fetcher, fs, progress).await
}

async fn apply_inner(
    plan: UpdatePlan,
    manifest: &Manifest,
    dirs: &DataDirs,
    run: &Path,
    fetcher: &dyn Fetcher,
    fs: &dyn FsOps,
    progress: &dyn Fn(Progress),
    active: &Arc<AtomicUsize>,
) -> std::result::Result<Installed, UpdateError> {
    manifest.validate().map_err(|e| UpdateError::Io(format!("invalid manifest: {e}")))?;
    // The plan must agree with the manifest: it decides what is written and deleted.
    let by_path: HashMap<&str, &FileEntry> = manifest.files.iter().map(|f| (f.path.as_str(), f)).collect();
    for w in &plan.write {
        if by_path.get(w.path.as_str()) != Some(&w) {
            return Err(UpdateError::Io(format!("plan entry {} is not in the manifest", w.path)));
        }
        if !plan.packs.iter().any(|(p, _)| p.id == w.pack) {
            return Err(UpdateError::BadPack(format!("no pack planned for {}", w.path)));
        }
    }
    // Ownership is enforced here, not trusted from the caller: only paths that
    // installed.json records may be deleted. A corrupt installed.json stops the update
    // rather than silently dropping ownership.
    let old = installed::load(dirs).map_err(|e| io_err("reading installed.json", format!("{e:#}")))?;
    for d in &plan.delete {
        if !path_is_safe(d) {
            return Err(UpdateError::Io(format!("unsafe path to delete: {d:?}")));
        }
        if !old.as_ref().is_some_and(|o| o.files.contains_key(d)) {
            return Err(UpdateError::Io(format!("refusing to delete {d}: not recorded in installed.json")));
        }
    }

    std::fs::create_dir_all(&dirs.root).map_err(|e| io_err("creating data directory", e))?;
    let needed: HashSet<&str> = plan.packs.iter().map(|(p, _)| p.id.as_str()).collect();
    prepare_staging(&dirs.staging, &needed).map_err(|e| io_err("clearing staging", e))?;
    std::fs::create_dir_all(run.join("x")).map_err(|e| io_err("creating staging", e))?;

    // Space: download + what gets written + a margin. Nothing to fetch or write: no check.
    // Packs already kept from an earlier run take no new space.
    if !(plan.write.is_empty() && plan.download_bytes == 0) {
        let write_bytes: u64 = plan.write.iter().map(|f| f.size).sum();
        let kept_bytes: u64 = plan
            .packs
            .iter()
            .filter(|(p, _)| {
                std::fs::metadata(dirs.staging.join("packs").join(&p.id)).is_ok_and(|m| m.len() == p.size)
            })
            .map(|(p, _)| p.size)
            .sum();
        let need = plan.download_bytes.saturating_sub(kept_bytes) + write_bytes + SPACE_MARGIN;
        let have = fs.available_space(&dirs.root).map_err(|e| io_err("checking free space", e))?;
        if have < need {
            return Err(UpdateError::NoSpace { need, have });
        }
    }

    // Download, verify and extract, four packs at a time.
    let total = plan.download_bytes;
    let done = Cell::new(0u64);
    let report = |n: u64| {
        done.set((done.get() + n).min(total));
        progress(Progress::Downloading { done: done.get(), total });
    };
    progress(Progress::Downloading { done: 0, total });
    // After a failure no new pack starts, but the ones already downloading finish and are
    // kept for the next run.
    let stop = Cell::new(false);
    let jobs = plan.packs.iter().map(|(pack, url)| {
        let wanted: Vec<FileEntry> = plan.write.iter().filter(|f| f.pack == pack.id).cloned().collect();
        let (stop, report) = (&stop, &report);
        async move {
            if stop.get() {
                return Ok(());
            }
            fetch_and_stage(pack, url, wanted, &dirs.staging, run, fetcher, report, active).await
        }
    });
    let mut running = stream::iter(jobs).buffer_unordered(PARALLEL_PACKS);
    let mut failed: Option<UpdateError> = None;
    while let Some(r) = running.next().await {
        if let Err(e) = r {
            stop.set(true);
            // An expired link wins: new links let the next attempt finish everything.
            if failed.is_none() || matches!(e, UpdateError::LinkExpired) {
                failed = Some(e);
            }
        }
    }
    drop(running);
    if let Some(e) = failed {
        return Err(e);
    }

    // From here on `game/` changes. Record everything that is about to be touched.
    let mut files: BTreeMap<String, InstalledFile> = old.as_ref().map(|o| o.files.clone()).unwrap_or_default();
    for w in &plan.write {
        files.insert(
            w.path.clone(),
            InstalledFile { size: w.size, sha256: w.sha256.clone(), pending: true },
        );
    }
    for d in &plan.delete {
        if let Some(rec) = files.get_mut(d) {
            rec.pending = true;
        }
    }
    let intermediate = Installed {
        format: installed::FORMAT,
        // Never a real build id while the update is unfinished.
        build: String::new(),
        platform: manifest.platform,
        files,
    };
    installed::store(dirs, &intermediate).map_err(|e| io_err("writing installed.json", format!("{e:#}")))?;

    let total_ops = plan.write.len() + plan.delete.len();
    let mut done_ops = 0usize;
    progress(Progress::Applying { done: 0, total: total_ops });

    // Deletes first: a path that changes between file and directory must be gone before
    // its replacement goes in.
    let kept: HashSet<String> = manifest.files.iter().map(|f| f.path.to_lowercase()).collect();
    for d in &plan.delete {
        if !kept.contains(&d.to_lowercase()) {
            let target = join_rel(&dirs.game, d);
            match std::fs::symlink_metadata(&target) {
                Err(e) if is_absent(&e) => prune_empty_parents(&dirs.game, &target),
                Err(e) => return Err(path_err(&target, e)),
                // Regular files only: never follow a symlink, never touch a directory.
                Ok(md) if md.is_file() => {
                    fs.remove_file(&target).map_err(|e| path_err(&target, e))?;
                    prune_empty_parents(&dirs.game, &target);
                }
                Ok(_) => progress(Progress::Skipped { path: d.clone() }),
            }
        }
        done_ops += 1;
        progress(Progress::Applying { done: done_ops, total: total_ops });
    }

    for w in &plan.write {
        let from = join_rel(&run.join("x").join(&w.pack), &w.path);
        let to = join_rel(&dirs.game, &w.path);
        clear_file_ancestors(&dirs.game, &w.path, old.as_ref(), fs)?;
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent).map_err(|e| path_err(parent, e))?;
        }
        if std::fs::symlink_metadata(&to).is_ok_and(|m| m.is_dir()) {
            // An empty directory where a file now goes (the file used to be a directory).
            // Never a non-empty one: that holds someone's files.
            std::fs::remove_dir(&to).map_err(|e| {
                if e.kind() == io::ErrorKind::DirectoryNotEmpty {
                    UpdateError::Io(format!("{} is a non-empty directory, expected a file", to.display()))
                } else {
                    path_err(&to, e)
                }
            })?;
        }
        fs.rename(&from, &to).map_err(|e| path_err(&to, e))?;
        done_ops += 1;
        progress(Progress::Applying { done: done_ops, total: total_ops });
    }

    let final_state = Installed {
        format: installed::FORMAT,
        build: manifest.build.clone(),
        platform: manifest.platform,
        files: manifest
            .files
            .iter()
            .map(|f| {
                (f.path.clone(), InstalledFile { size: f.size, sha256: f.sha256.clone(), pending: false })
            })
            .collect(),
    };
    installed::store(dirs, &final_state).map_err(|e| io_err("writing installed.json", format!("{e:#}")))?;
    Ok(final_state)
}

/// After deleting an owned file, removes parent directories that became empty, walking up
/// and stopping at `game/` or at the first directory that is not empty (`remove_dir` only
/// succeeds on empty ones).
fn prune_empty_parents(game: &Path, deleted: &Path) {
    let mut cur = deleted.parent();
    while let Some(dir) = cur {
        if dir == game || !dir.starts_with(game) || std::fs::remove_dir(dir).is_err() {
            break;
        }
        cur = dir.parent();
    }
}

/// If a parent component of `rel` is a regular file where a directory must go (a file that
/// became a directory), delete it when the launcher owns it; otherwise fail, never delete.
fn clear_file_ancestors(
    game: &Path,
    rel: &str,
    old: Option<&Installed>,
    fs: &dyn FsOps,
) -> std::result::Result<(), UpdateError> {
    let parts: Vec<&str> = rel.split('/').collect();
    let mut dir = game.to_path_buf();
    let mut rel_prefix = String::new();
    for c in &parts[..parts.len() - 1] {
        dir.push(c);
        if !rel_prefix.is_empty() {
            rel_prefix.push('/');
        }
        rel_prefix.push_str(c);
        match std::fs::symlink_metadata(&dir) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(path_err(&dir, e)),
            Ok(md) if md.is_dir() => {}
            Ok(md) if md.is_file() && old.is_some_and(|o| o.files.contains_key(&rel_prefix)) => {
                fs.remove_file(&dir).map_err(|e| path_err(&dir, e))?;
                return Ok(());
            }
            Ok(_) => {
                return Err(UpdateError::Io(format!(
                    "{} is in the way and is not a launcher file",
                    dir.display()
                )));
            }
        }
    }
    Ok(())
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn sharing_and_lock_violations_are_locked() {
        for code in [32, 33] {
            let e = io::Error::from_raw_os_error(code);
            assert!(matches!(path_err(Path::new("x"), e), UpdateError::Locked(_)), "{code}");
        }
        let e = io::Error::from_raw_os_error(2);
        assert!(matches!(path_err(Path::new("x"), e), UpdateError::Io(_)));
    }
}

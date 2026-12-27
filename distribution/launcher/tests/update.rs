use async_trait::async_trait;
use dist_format::{FileEntry, Manifest, PackEntry, Platform, sha256_hex, write_pack};
use launcher::DataDirs;
use launcher::installed::{self, Installed};
use launcher::update::{
    Fetcher, FsOps, HttpFetcher, LinkExpired, Progress, RETRY_DELAYS, RealFs, TooLarge, UpdateError, UpdatePlan, apply,
    apply_refreshing, plan,
};
use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

type Files<'a> = &'a [(&'a str, &'a [u8], bool, &'a str)];

struct Build {
    manifest: Manifest,
    urls: HashMap<String, String>,
    packs: HashMap<String, Vec<u8>>, // url -> bytes
}

/// Builds real tar.zst packs with dist-format's writer. Last tuple field groups files into packs.
fn build(name: &str, files: Files) -> Build {
    let src = tempfile::tempdir().unwrap();
    let mut groups: Vec<(String, Vec<(String, PathBuf)>)> = Vec::new();
    for (i, (path, bytes, _, group)) in files.iter().enumerate() {
        let abs = src.path().join(format!("f{i}"));
        std::fs::write(&abs, bytes).unwrap();
        match groups.iter_mut().find(|g| g.0 == *group) {
            Some(g) => g.1.push((path.to_string(), abs)),
            None => groups.push((group.to_string(), vec![(path.to_string(), abs)])),
        }
    }
    let mut packs = Vec::new();
    let mut pack_bytes = HashMap::new();
    let mut urls = HashMap::new();
    let mut ids: HashMap<String, String> = HashMap::new();
    for (g, entries) in &groups {
        let bytes = write_pack(entries).unwrap();
        let id = sha256_hex(&bytes);
        let url = format!("mem://{id}?X-Amz-Signature=secret");
        packs.push(PackEntry { id: id.clone(), size: bytes.len() as u64 });
        pack_bytes.insert(url.clone(), bytes);
        urls.insert(id.clone(), url);
        ids.insert(g.clone(), id);
    }
    let fl = files
        .iter()
        .map(|(path, bytes, exec, group)| FileEntry {
            path: path.to_string(),
            size: bytes.len() as u64,
            sha256: sha256_hex(bytes),
            exec: *exec,
            pack: ids[*group].clone(),
        })
        .collect();
    let manifest = Manifest {
        format: 1,
        build: name.into(),
        platform: Platform::WindowsX64,
        launch: "bin/kubache.exe".into(),
        files: fl,
        packs,
    };
    manifest.validate().unwrap();
    Build { manifest, urls, packs: pack_bytes }
}

const V1: Files = &[
    ("bin/kubache.exe", b"exe-v1", true, "a"),
    ("resources/a.txt", b"alpha-1", false, "b"),
    ("resources/b.txt", b"bravo-1", false, "b"),
    ("data/c/x.bin", b"xbin-v1", false, "c"),
    ("data/d.txt", b"dtxt-v1", false, "c"),
];

struct MemFetcher {
    packs: Mutex<HashMap<String, Vec<u8>>>,
    calls: AtomicUsize,
}

impl MemFetcher {
    fn new(b: &Build) -> Self {
        MemFetcher { packs: Mutex::new(b.packs.clone()), calls: AtomicUsize::new(0) }
    }
    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

#[async_trait(?Send)]
impl Fetcher for MemFetcher {
    async fn fetch(&self, url: &str, dest: &Path, progress: &dyn Fn(u64)) -> anyhow::Result<()> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let bytes = self
            .packs
            .lock()
            .unwrap()
            .get(url)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("404"))?;
        std::fs::create_dir_all(dest.parent().unwrap())?;
        std::fs::write(dest, &bytes)?;
        progress(bytes.len() as u64 / 2);
        progress(bytes.len() as u64 - bytes.len() as u64 / 2);
        Ok(())
    }
}

#[derive(Default)]
struct FaultyFs {
    renames: AtomicUsize,
    fail_on: Option<usize>,
    deny: bool,
    deny_remove: bool,
    space: Option<u64>,
}

impl FsOps for FaultyFs {
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        let n = self.renames.fetch_add(1, Ordering::SeqCst) + 1;
        if self.deny {
            return Err(io::Error::from(io::ErrorKind::PermissionDenied));
        }
        if self.fail_on == Some(n) {
            return Err(io::Error::other("injected crash"));
        }
        std::fs::rename(from, to)
    }
    fn available_space(&self, path: &Path) -> io::Result<u64> {
        match self.space {
            Some(s) => Ok(s),
            None => RealFs.available_space(path),
        }
    }
    fn remove_file(&self, path: &Path) -> io::Result<()> {
        if self.deny_remove {
            return Err(io::Error::from(io::ErrorKind::PermissionDenied));
        }
        std::fs::remove_file(path)
    }
}

fn dirs() -> (tempfile::TempDir, DataDirs) {
    let t = tempfile::tempdir().unwrap();
    let d = DataDirs::at(&t.path().join("Пользователь Тест").join("Kubache"));
    (t, d)
}

fn mk_plan(b: &Build, d: &DataDirs, full: bool) -> UpdatePlan {
    let inst = installed::load(d).unwrap();
    plan(&b.manifest, &b.urls, inst.as_ref(), &d.game, full).unwrap()
}

async fn run(
    b: &Build,
    d: &DataDirs,
    f: &MemFetcher,
    fs: &dyn FsOps,
    full: bool,
) -> Result<Installed, UpdateError> {
    let p = mk_plan(b, d, full);
    apply(p, &b.manifest, d, f, fs, &|_| {}).await
}

fn read(d: &DataDirs, rel: &str) -> Vec<u8> {
    std::fs::read(d.game.join(rel)).unwrap()
}

fn assert_matches(b: &Build, d: &DataDirs) {
    for f in &b.manifest.files {
        let bytes =
            std::fs::read(d.game.join(&f.path)).unwrap_or_else(|_| panic!("missing {}", f.path));
        assert_eq!(sha256_hex(&bytes), f.sha256, "{}", f.path);
    }
}

fn staging_empty(d: &DataDirs) -> bool {
    !d.staging.exists() || std::fs::read_dir(&d.staging).unwrap().next().is_none()
}

/// After a failed run: nothing in staging but `packs/`, and that holds only verified packs
/// (file name == sha256 of the content), kept for the next run.
fn staging_clean(d: &DataDirs) -> bool {
    if !d.staging.exists() {
        return true;
    }
    for e in std::fs::read_dir(&d.staging).unwrap() {
        let e = e.unwrap();
        if e.file_name() != "packs" {
            return false;
        }
        for p in std::fs::read_dir(e.path()).unwrap() {
            let p = p.unwrap();
            let bytes = std::fs::read(p.path()).unwrap();
            if p.file_name().to_string_lossy() != sha256_hex(&bytes) {
                return false;
            }
        }
    }
    true
}

fn kept_packs(d: &DataDirs) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(d.staging.join("packs"))
        .map(|r| r.map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default();
    v.sort();
    v
}

#[tokio::test]
async fn fresh_install() {
    let (_t, d) = dirs();
    let b = build("b1", V1);
    let f = MemFetcher::new(&b);
    let inst = run(&b, &d, &f, &RealFs, false).await.unwrap();
    assert_matches(&b, &d);
    assert_eq!(f.calls(), 3);
    assert_eq!(inst.build, "b1");
    assert_eq!(inst.files.len(), 5);
    assert!(inst.files.values().all(|x| !x.pending));
    assert_eq!(installed::load(&d).unwrap().unwrap(), inst);
    assert!(staging_empty(&d));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let m = std::fs::metadata(d.game.join("bin/kubache.exe")).unwrap();
        assert_eq!(m.permissions().mode() & 0o777, 0o755);
    }
}

#[tokio::test]
async fn up_to_date_is_noop() {
    let (_t, d) = dirs();
    let b = build("b1", V1);
    let f = MemFetcher::new(&b);
    run(&b, &d, &f, &RealFs, false).await.unwrap();
    let before = f.calls();
    let p = mk_plan(&b, &d, false);
    assert!(p.packs.is_empty() && p.write.is_empty() && p.delete.is_empty());
    assert_eq!(p.download_bytes, 0);
    run(&b, &d, &f, &RealFs, false).await.unwrap();
    assert_eq!(f.calls(), before);
}

#[tokio::test]
async fn one_changed_file_fetches_one_pack() {
    let (_t, d) = dirs();
    let b1 = build("b1", V1);
    run(&b1, &d, &MemFetcher::new(&b1), &RealFs, false).await.unwrap();
    let mut v2: Vec<_> = V1.to_vec();
    v2[1] = ("resources/a.txt", b"alpha-2-longer", false, "b");
    let b2 = build("b2", &v2);
    let p = mk_plan(&b2, &d, false);
    assert_eq!(p.write.len(), 1);
    assert_eq!(p.packs.len(), 1);
    assert_eq!(p.download_bytes, p.packs[0].0.size);
    let f = MemFetcher::new(&b2);
    run(&b2, &d, &f, &RealFs, false).await.unwrap();
    assert_eq!(f.calls(), 1);
    assert_matches(&b2, &d);
    assert_eq!(installed::load(&d).unwrap().unwrap().build, "b2");
}

#[tokio::test]
async fn removed_file_deleted() {
    let (_t, d) = dirs();
    let b1 = build("b1", V1);
    run(&b1, &d, &MemFetcher::new(&b1), &RealFs, false).await.unwrap();
    let v2: Vec<_> = V1.iter().copied().filter(|x| x.0 != "data/d.txt").collect();
    let b2 = build("b2", &v2);
    let p = mk_plan(&b2, &d, false);
    assert_eq!(p.delete, vec!["data/d.txt".to_string()]);
    run(&b2, &d, &MemFetcher::new(&b2), &RealFs, false).await.unwrap();
    assert!(!d.game.join("data/d.txt").exists());
    assert!(d.game.join("data/c/x.bin").exists());
    assert!(!installed::load(&d).unwrap().unwrap().files.contains_key("data/d.txt"));
}

#[tokio::test]
async fn user_files_untouched() {
    let (_t, d) = dirs();
    let b1 = build("b1", V1);
    // User files exist before the very first install, and the install writes next to them.
    std::fs::create_dir_all(d.game.join("home/logs")).unwrap();
    std::fs::create_dir_all(d.game.join("home/crash-reports")).unwrap();
    std::fs::create_dir_all(d.game.join("data")).unwrap();
    std::fs::write(d.game.join("home/logs/latest.log"), b"log").unwrap();
    std::fs::write(d.game.join("home/crash-reports/x.txt"), b"crash").unwrap();
    std::fs::write(d.game.join("data/mine.txt"), b"mine").unwrap();
    run(&b1, &d, &MemFetcher::new(&b1), &RealFs, false).await.unwrap();
    // Next build drops files and changes others.
    let v2: Vec<_> = V1.iter().copied().filter(|x| x.0 != "data/d.txt").collect();
    let b2 = build("b2", &v2);
    run(&b2, &d, &MemFetcher::new(&b2), &RealFs, true).await.unwrap();
    assert_eq!(read(&d, "home/logs/latest.log"), b"log");
    assert_eq!(read(&d, "home/crash-reports/x.txt"), b"crash");
    assert_eq!(read(&d, "data/mine.txt"), b"mine");
    assert!(!d.game.join("data/d.txt").exists());
}

fn v2_all_changed() -> Vec<(&'static str, &'static [u8], bool, &'static str)> {
    vec![
        ("bin/kubache.exe", b"exe-v2", true, "a"),
        ("resources/a.txt", b"alpha-2", false, "b"),
        ("resources/b.txt", b"bravo-2", false, "b"),
        ("data/c/x.bin", b"xbin-v2", false, "c"),
        ("data/d.txt", b"dtxt-v2", false, "c"),
    ]
}

#[tokio::test]
async fn interrupted_apply_recovers() {
    let (_t, d) = dirs();
    let b1 = build("b1", V1);
    run(&b1, &d, &MemFetcher::new(&b1), &RealFs, false).await.unwrap();
    let b2 = build("b2", &v2_all_changed());
    let faulty = FaultyFs { fail_on: Some(3), ..Default::default() };
    let err = run(&b2, &d, &MemFetcher::new(&b2), &faulty, false).await.unwrap_err();
    assert!(matches!(err, UpdateError::Io(_)), "{err:?}");
    // The intermediate installed.json exists and marks everything pending.
    let mid = installed::load(&d).unwrap().unwrap();
    assert!(mid.files.values().all(|x| x.pending));
    assert_eq!(mid.build, "");
    // Staging was cleaned even on error (verified packs are kept for the next run).
    assert!(staging_clean(&d));
    // Next run: no full_check, real fs.
    run(&b2, &d, &MemFetcher::new(&b2), &RealFs, false).await.unwrap();
    assert_matches(&b2, &d);
    let fin = installed::load(&d).unwrap().unwrap();
    assert_eq!(fin.build, "b2");
    assert!(fin.files.values().all(|x| !x.pending));
}

#[tokio::test]
async fn interrupted_fresh_install_recovers() {
    let (_t, d) = dirs();
    let b = build("b1", V1);
    let faulty = FaultyFs { fail_on: Some(2), ..Default::default() };
    run(&b, &d, &MemFetcher::new(&b), &faulty, false).await.unwrap_err();
    let mid = installed::load(&d).unwrap().unwrap();
    assert_eq!(mid.files.len(), 5);
    assert_eq!(mid.build, "");
    run(&b, &d, &MemFetcher::new(&b), &RealFs, false).await.unwrap();
    assert_matches(&b, &d);
}

#[tokio::test]
async fn interrupted_apply_keeps_ownership() {
    let (_t, d) = dirs();
    let b1 = build("b1", V1);
    run(&b1, &d, &MemFetcher::new(&b1), &RealFs, false).await.unwrap();
    // v2 adds a brand new file; crash on the last rename, so new.txt (renamed
    // earlier, in manifest order) is already in place when the crash happens.
    let mut v2 = v2_all_changed();
    v2.insert(0, ("data/new.txt", b"new", false, "c"));
    let b2 = build("b2", &v2);
    assert_eq!(b2.manifest.files.len(), 6);
    let faulty = FaultyFs { fail_on: Some(6), ..Default::default() };
    run(&b2, &d, &MemFetcher::new(&b2), &faulty, false).await.unwrap_err();
    assert!(d.game.join("data/new.txt").exists());
    let mid = installed::load(&d).unwrap().unwrap();
    assert!(mid.files.get("data/new.txt").is_some_and(|x| x.pending));
    // The next manifest drops new.txt: it is deleted because it stayed owned.
    let b3 = build("b3", V1);
    run(&b3, &d, &MemFetcher::new(&b3), &RealFs, false).await.unwrap();
    assert!(!d.game.join("data/new.txt").exists());
    assert_matches(&b3, &d);
}

#[tokio::test]
async fn locked_file_reports_locked() {
    let (_t, d) = dirs();
    let b1 = build("b1", V1);
    run(&b1, &d, &MemFetcher::new(&b1), &RealFs, false).await.unwrap();
    let b2 = build("b2", &v2_all_changed());
    let deny = FaultyFs { deny: true, ..Default::default() };
    let err = run(&b2, &d, &MemFetcher::new(&b2), &deny, false).await.unwrap_err();
    match err {
        UpdateError::Locked(p) => assert!(p.starts_with(&d.game), "{p:?}"),
        e => panic!("{e:?}"),
    }
    // Old files still intact, retry succeeds.
    assert_eq!(read(&d, "data/d.txt"), b"dtxt-v1");
    run(&b2, &d, &MemFetcher::new(&b2), &RealFs, false).await.unwrap();
    assert_matches(&b2, &d);
}

#[tokio::test]
async fn locked_delete_reports_locked() {
    let (_t, d) = dirs();
    let b1 = build("b1", V1);
    run(&b1, &d, &MemFetcher::new(&b1), &RealFs, false).await.unwrap();
    let v2: Vec<_> = V1.iter().copied().filter(|x| x.0 != "data/d.txt").collect();
    let b2 = build("b2", &v2);
    let deny = FaultyFs { deny_remove: true, ..Default::default() };
    let err = run(&b2, &d, &MemFetcher::new(&b2), &deny, false).await.unwrap_err();
    assert!(matches!(err, UpdateError::Locked(_)), "{err:?}");
    assert!(installed::load(&d).unwrap().unwrap().files["data/d.txt"].pending);
    run(&b2, &d, &MemFetcher::new(&b2), &RealFs, false).await.unwrap();
    assert!(!d.game.join("data/d.txt").exists());
}

#[tokio::test]
async fn bad_pack_rejected() {
    let (_t, d) = dirs();
    let b1 = build("b1", V1);
    run(&b1, &d, &MemFetcher::new(&b1), &RealFs, false).await.unwrap();
    let b2 = build("b2", &v2_all_changed());
    let f = MemFetcher::new(&b2);
    {
        let mut m = f.packs.lock().unwrap();
        let url = b2.urls[&b2.manifest.packs[1].id].clone();
        let v = m.get_mut(&url).unwrap();
        let n = v.len() / 2;
        v[n] ^= 0xff;
    }
    let err = run(&b2, &d, &f, &RealFs, false).await.unwrap_err();
    assert!(matches!(err, UpdateError::BadPack(_)), "{err:?}");
    assert_eq!(read(&d, "bin/kubache.exe"), b"exe-v1");
    assert_eq!(read(&d, "data/d.txt"), b"dtxt-v1");
    assert_eq!(installed::load(&d).unwrap().unwrap().build, "b1");
    assert!(staging_clean(&d));
    assert!(!kept_packs(&d).contains(&b2.manifest.packs[1].id), "a bad pack is never kept");
}

#[tokio::test]
async fn pack_missing_a_wanted_file_is_rejected() {
    let (_t, d) = dirs();
    // Pack "b" really holds only a.txt, but the manifest claims b.txt lives there too.
    let thin = build("x", &[("bin/kubache.exe", b"e", true, "a"), ("resources/a.txt", b"alpha-1", false, "b")]);
    let mut b = build("b1", V1);
    let old_id = b.manifest.files[1].pack.clone();
    let thin_id = thin.manifest.files[1].pack.clone();
    let thin_bytes = thin.packs[&thin.urls[&thin_id]].clone();
    let old_url = b.urls.remove(&old_id).unwrap();
    b.packs.remove(&old_url);
    let new_url = format!("mem://{thin_id}");
    b.packs.insert(new_url.clone(), thin_bytes.clone());
    b.urls.insert(thin_id.clone(), new_url);
    for p in &mut b.manifest.packs {
        if p.id == old_id {
            p.id = thin_id.clone();
            p.size = thin_bytes.len() as u64;
        }
    }
    for f in &mut b.manifest.files {
        if f.pack == old_id {
            f.pack = thin_id.clone();
        }
    }
    let err = run(&b, &d, &MemFetcher::new(&b), &RealFs, false).await.unwrap_err();
    assert!(matches!(err, UpdateError::BadPack(_)), "{err:?}");
    assert!(!d.game.exists() || std::fs::read_dir(&d.game).unwrap().next().is_none());
    assert!(installed::load(&d).unwrap().is_none());
}

#[tokio::test]
async fn bad_file_inside_good_pack_rejected() {
    let (_t, d) = dirs();
    let mut b = build("b1", V1);
    // The manifest lies about one file's hash; the pack itself is authentic.
    b.manifest.files[3].sha256 = sha256_hex(b"something else");
    let err = run(&b, &d, &MemFetcher::new(&b), &RealFs, false).await.unwrap_err();
    assert!(matches!(err, UpdateError::BadFile(_)), "{err:?}");
    assert!(!d.game.join("bin/kubache.exe").exists());
}

#[tokio::test]
async fn no_space() {
    let (_t, d) = dirs();
    let b = build("b1", V1);
    let f = MemFetcher::new(&b);
    let fs = FaultyFs { space: Some(1 << 20), ..Default::default() };
    let err = run(&b, &d, &f, &fs, false).await.unwrap_err();
    match err {
        UpdateError::NoSpace { need, have } => {
            assert_eq!(have, 1 << 20);
            let p = mk_plan(&b, &d, false);
            let sum: u64 = p.write.iter().map(|w| w.size).sum();
            assert_eq!(need, p.download_bytes + sum + 64 * 1024 * 1024);
        }
        e => panic!("{e:?}"),
    }
    assert_eq!(f.calls(), 0);
    assert!(!d.game.exists());
}

#[tokio::test]
async fn full_check_repairs_corruption() {
    let (_t, d) = dirs();
    let b = build("b1", V1);
    run(&b, &d, &MemFetcher::new(&b), &RealFs, false).await.unwrap();
    std::fs::write(d.game.join("resources/a.txt"), b"alpha-X").unwrap(); // same size
    assert!(mk_plan(&b, &d, false).write.is_empty());
    let p = mk_plan(&b, &d, true);
    assert_eq!(p.write.len(), 1);
    run(&b, &d, &MemFetcher::new(&b), &RealFs, true).await.unwrap();
    assert_eq!(read(&d, "resources/a.txt"), b"alpha-1");
}

#[tokio::test]
async fn size_change_is_caught_by_fast_check() {
    let (_t, d) = dirs();
    let b = build("b1", V1);
    run(&b, &d, &MemFetcher::new(&b), &RealFs, false).await.unwrap();
    std::fs::write(d.game.join("resources/a.txt"), b"short").unwrap();
    std::fs::remove_file(d.game.join("data/d.txt")).unwrap();
    assert_eq!(mk_plan(&b, &d, false).write.len(), 2);
}

#[tokio::test]
async fn deleting_a_directory_is_skipped_and_reported() {
    let (_t, d) = dirs();
    let b1 = build("b1", V1);
    run(&b1, &d, &MemFetcher::new(&b1), &RealFs, false).await.unwrap();
    // The owned file data/d.txt was replaced by a directory holding user data.
    std::fs::remove_file(d.game.join("data/d.txt")).unwrap();
    std::fs::create_dir_all(d.game.join("data/d.txt")).unwrap();
    std::fs::write(d.game.join("data/d.txt/keep.txt"), b"keep").unwrap();
    let v2: Vec<_> = V1.iter().copied().filter(|x| x.0 != "data/d.txt").collect();
    let b2 = build("b2", &v2);
    let p = mk_plan(&b2, &d, false);
    assert_eq!(p.delete, vec!["data/d.txt".to_string()]);
    let skipped = Mutex::new(Vec::new());
    apply(p, &b2.manifest, &d, &MemFetcher::new(&b2), &RealFs, &|pr| {
        if let Progress::Skipped { path } = pr {
            skipped.lock().unwrap().push(path);
        }
    })
    .await
    .unwrap();
    assert_eq!(read(&d, "data/d.txt/keep.txt"), b"keep");
    assert_eq!(skipped.into_inner().unwrap(), vec!["data/d.txt".to_string()]);
    assert!(!installed::load(&d).unwrap().unwrap().files.contains_key("data/d.txt"));
}

#[tokio::test]
async fn progress_totals_are_consistent() {
    let (_t, d) = dirs();
    let b = build("b1", V1);
    let seen = Mutex::new(Vec::new());
    let p = mk_plan(&b, &d, false);
    let total_expected = p.download_bytes;
    apply(p, &b.manifest, &d, &MemFetcher::new(&b), &RealFs, &|pr| seen.lock().unwrap().push(pr))
        .await
        .unwrap();
    let seen = seen.into_inner().unwrap();
    let mut last = 0;
    for pr in &seen {
        if let Progress::Downloading { done, total } = pr {
            assert_eq!(*total, total_expected);
            assert!(*done >= last && *done <= *total);
            last = *done;
        }
    }
    assert_eq!(last, total_expected);
    assert!(seen.iter().any(|p| matches!(p, Progress::Applying { done: 5, total: 5 })));
}

#[test]
fn plan_rejects_missing_url() {
    let b = build("b1", V1);
    let err = plan(&b.manifest, &HashMap::new(), None, Path::new("nope"), false);
    assert!(err.is_err());
}

#[test]
fn pending_entry_is_never_trusted() {
    let (_t, d) = dirs();
    let b = build("b1", V1);
    std::fs::create_dir_all(d.game.join("bin")).unwrap();
    // Same size as the manifest entry, other content: the record alone is never trusted.
    std::fs::write(d.game.join("bin/kubache.exe"), b"exe-v9").unwrap();
    let mut files = std::collections::BTreeMap::new();
    let m = &b.manifest.files[0];
    files.insert(
        m.path.clone(),
        installed::InstalledFile { size: m.size, sha256: m.sha256.clone(), pending: true },
    );
    files.insert(
        "gone.txt".into(),
        installed::InstalledFile { size: 1, sha256: "ab".repeat(32), pending: true },
    );
    let inst = Installed { format: 1, build: String::new(), platform: Platform::WindowsX64, files };
    let p = plan(&b.manifest, &b.urls, Some(&inst), &d.game, false).unwrap();
    assert!(p.write.iter().any(|w| w.path == "bin/kubache.exe"));
    assert_eq!(p.delete, vec!["gone.txt".to_string()]);
}

// ---- HttpFetcher ----

async fn serve(responses: Vec<Option<Vec<u8>>>) -> (String, tokio::task::JoinHandle<()>) {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    let h = tokio::spawn(async move {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        for r in responses {
            let (mut s, _) = l.accept().await.unwrap();
            let mut buf = [0u8; 2048];
            let _ = s.read(&mut buf).await;
            if let Some(body) = r {
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = s.write_all(head.as_bytes()).await;
                let _ = s.write_all(&body).await;
            }
            // None: drop the connection without answering.
        }
    });
    (format!("http://{addr}/pack?X-Amz-Signature=secret"), h)
}

#[tokio::test]
async fn http_fetcher_retries_and_streams() {
    let (url, h) = serve(vec![None, Some(b"hello world".to_vec())]).await;
    let t = tempfile::tempdir().unwrap();
    let dest = t.path().join("Пользователь Тест").join("p");
    let f = HttpFetcher::with_delays(vec![Duration::ZERO; 3]).unwrap();
    let got = AtomicUsize::new(0);
    f.fetch(&url, &dest, &|n| {
        got.fetch_add(n as usize, Ordering::SeqCst);
    })
    .await
    .unwrap();
    h.await.unwrap();
    assert_eq!(std::fs::read(&dest).unwrap(), b"hello world");
    assert_eq!(got.load(Ordering::SeqCst), 11);
}

/// A server that answers with a chunked body that never ends.
async fn serve_endless() -> String {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        while let Ok((mut s, _)) = l.accept().await {
            tokio::spawn(async move {
                let mut buf = [0u8; 2048];
                let _ = s.read(&mut buf).await;
                let head = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n";
                if s.write_all(head.as_bytes()).await.is_err() {
                    return;
                }
                let chunk = format!("4000\r\n{}\r\n", "x".repeat(0x4000));
                while s.write_all(chunk.as_bytes()).await.is_ok() {}
            });
        }
    });
    format!("http://{addr}/manifest?X-Amz-Signature=secret")
}

#[tokio::test]
async fn http_fetcher_limit_checked_before_and_while_downloading() {
    let t = tempfile::tempdir().unwrap();
    let dest = t.path().join("m");
    let f = HttpFetcher::with_delays(vec![Duration::ZERO; 3]).unwrap();

    // Exactly the limit is fine.
    let (url, h) = serve(vec![Some(vec![7u8; 100])]).await;
    f.fetch_limited(&url, &dest, 100, &|_| {}).await.unwrap();
    h.await.unwrap();
    assert_eq!(std::fs::read(&dest).unwrap().len(), 100);

    // Content-Length over the limit: refused, and not retried (the server answers only once).
    let (url, h) = serve(vec![Some(vec![7u8; 101])]).await;
    let err = f.fetch_limited(&url, &dest, 100, &|_| {}).await.unwrap_err();
    h.await.unwrap();
    assert!(err.downcast_ref::<TooLarge>().is_some(), "{err:#}");

    // A body without a length that never ends: stopped once past the limit.
    let url = serve_endless().await;
    let err = tokio::time::timeout(Duration::from_secs(20), f.fetch_limited(&url, &dest, 1 << 20, &|_| {}))
        .await
        .expect("the download must stop at the limit")
        .unwrap_err();
    assert!(err.downcast_ref::<TooLarge>().is_some(), "{err:#}");
    assert!(!format!("{err:#} {err:?}").contains("secret"));
    assert!(std::fs::metadata(&dest).map_or(0, |m| m.len()) <= 1 << 20);
}

#[tokio::test]
async fn http_fetcher_errors_hide_the_url() {
    // Nothing listens on this port: every attempt fails.
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    drop(l);
    let url = format!("http://127.0.0.1:{port}/pack?X-Amz-Signature=secret");
    let t = tempfile::tempdir().unwrap();
    let f = HttpFetcher::with_delays(vec![Duration::ZERO; 3]).unwrap();
    let err = f.fetch(&url, &t.path().join("p"), &|_| {}).await.unwrap_err();
    let text = format!("{err:#} {err:?}");
    assert!(!text.contains("secret"), "{text}");
    assert!(!text.contains("X-Amz"), "{text}");
}

#[tokio::test]
async fn file_becomes_directory() {
    let (_t, d) = dirs();
    let b1 = build("b1", &[("bin/kubache.exe", b"e", true, "a"), ("foo", b"file", false, "a")]);
    run(&b1, &d, &MemFetcher::new(&b1), &RealFs, false).await.unwrap();
    std::fs::create_dir_all(d.game.join("home")).unwrap();
    std::fs::write(d.game.join("home/keep.txt"), b"keep").unwrap();
    let b2 = build("b2", &[("bin/kubache.exe", b"e", true, "a"), ("foo/bar", b"bar", false, "a")]);
    run(&b2, &d, &MemFetcher::new(&b2), &RealFs, false).await.unwrap();
    assert_matches(&b2, &d);
    assert!(d.game.join("foo").is_dir());
    assert_eq!(read(&d, "home/keep.txt"), b"keep");
}

#[tokio::test]
async fn directory_becomes_file() {
    let (_t, d) = dirs();
    let b1 = build("b1", &[("bin/kubache.exe", b"e", true, "a"), ("foo/bar", b"bar", false, "a")]);
    run(&b1, &d, &MemFetcher::new(&b1), &RealFs, false).await.unwrap();
    std::fs::create_dir_all(d.game.join("home")).unwrap();
    std::fs::write(d.game.join("home/keep.txt"), b"keep").unwrap();
    let b2 = build("b2", &[("bin/kubache.exe", b"e", true, "a"), ("foo", b"file", false, "a")]);
    run(&b2, &d, &MemFetcher::new(&b2), &RealFs, false).await.unwrap();
    assert_matches(&b2, &d);
    assert!(d.game.join("foo").is_file());
    assert_eq!(read(&d, "home/keep.txt"), b"keep");
}

#[tokio::test]
async fn unowned_file_in_the_way_is_an_error_not_deleted() {
    let (_t, d) = dirs();
    std::fs::create_dir_all(&d.game).unwrap();
    std::fs::write(d.game.join("foo"), b"users").unwrap();
    let b = build("b1", &[("bin/kubache.exe", b"e", true, "a"), ("foo/bar", b"bar", false, "a")]);
    let err = run(&b, &d, &MemFetcher::new(&b), &RealFs, false).await.unwrap_err();
    assert!(matches!(err, UpdateError::Io(_)), "{err:?}");
    assert_eq!(read(&d, "foo"), b"users");
}

#[tokio::test]
async fn empty_parent_dirs_are_pruned_but_not_user_dirs() {
    let (_t, d) = dirs();
    let b1 = build("b1", V1);
    run(&b1, &d, &MemFetcher::new(&b1), &RealFs, false).await.unwrap();
    std::fs::write(d.game.join("resources/user.txt"), b"u").unwrap();
    let v2: Vec<_> =
        V1.iter().copied().filter(|x| x.0 != "data/c/x.bin" && x.0 != "resources/a.txt").collect();
    let b2 = build("b2", &v2);
    run(&b2, &d, &MemFetcher::new(&b2), &RealFs, false).await.unwrap();
    assert!(!d.game.join("data/c").exists());
    assert!(d.game.join("data").is_dir());
    assert_eq!(read(&d, "resources/user.txt"), b"u");
}

#[tokio::test]
async fn delete_of_unowned_path_is_refused() {
    let (_t, d) = dirs();
    let b = build("b1", V1);
    std::fs::create_dir_all(&d.game).unwrap();
    std::fs::write(d.game.join("precious.txt"), b"p").unwrap();
    let mut p = mk_plan(&b, &d, false);
    p.delete.push("precious.txt".into());
    let err = apply(p, &b.manifest, &d, &MemFetcher::new(&b), &RealFs, &|_| {}).await.unwrap_err();
    assert!(matches!(err, UpdateError::Io(_)), "{err:?}");
    assert_eq!(read(&d, "precious.txt"), b"p");
}

#[tokio::test]
async fn corrupt_installed_json_fails_apply() {
    let (_t, d) = dirs();
    let b = build("b1", V1);
    let p = mk_plan(&b, &d, false);
    std::fs::create_dir_all(&d.root).unwrap();
    std::fs::write(&d.installed_file, b"{ not json").unwrap();
    let err = apply(p, &b.manifest, &d, &MemFetcher::new(&b), &RealFs, &|_| {}).await.unwrap_err();
    assert!(matches!(err, UpdateError::Io(_)), "{err:?}");
    assert!(!d.game.exists());
}

#[tokio::test]
async fn noop_apply_skips_space_check() {
    let (_t, d) = dirs();
    let b = build("b1", V1);
    run(&b, &d, &MemFetcher::new(&b), &RealFs, false).await.unwrap();
    let fs = FaultyFs { space: Some(1), ..Default::default() };
    run(&b, &d, &MemFetcher::new(&b), &fs, false).await.unwrap();
}

#[tokio::test]
async fn directory_becomes_file_then_crash_recovers() {
    let (_t, d) = dirs();
    let b1 = build(
        "b1",
        &[("bin/kubache.exe", b"e", true, "a"), ("foo/bar", b"bar", false, "a"), ("z", b"z1", false, "a")],
    );
    run(&b1, &d, &MemFetcher::new(&b1), &RealFs, false).await.unwrap();
    let b2 = build(
        "b2",
        &[("bin/kubache.exe", b"e", true, "a"), ("foo", b"file", false, "a"), ("z", b"z2-new", false, "a")],
    );
    // Renames: foo (1st), z (2nd, fails). foo/bar is already deleted and foo is a file.
    let faulty = FaultyFs { fail_on: Some(2), ..Default::default() };
    run(&b2, &d, &MemFetcher::new(&b2), &faulty, false).await.unwrap_err();
    assert!(d.game.join("foo").is_file());
    run(&b2, &d, &MemFetcher::new(&b2), &RealFs, false).await.unwrap();
    assert_matches(&b2, &d);
    assert_eq!(installed::load(&d).unwrap().unwrap().build, "b2");
}

#[tokio::test]
async fn failed_pack_waits_for_slow_extraction_before_cleanup() {
    let (_t, d) = dirs();
    let b = build("b1", V1);
    let f = MemFetcher::new(&b);
    // Tamper with the second pack: it fails its hash check at once, while the first pack's
    // extraction (slowed by the hook) is still running on a blocking thread.
    {
        let mut m = f.packs.lock().unwrap();
        let url = b.urls[&b.manifest.packs[1].id].clone();
        m.get_mut(&url).unwrap()[0] ^= 0xff;
    }
    launcher::update::EXTRACT_DELAY_MS.store(400, Ordering::Relaxed);
    let err = run(&b, &d, &f, &RealFs, false).await.unwrap_err();
    launcher::update::EXTRACT_DELAY_MS.store(0, Ordering::Relaxed);
    assert!(matches!(err, UpdateError::BadPack(_)), "{err:?}");
    assert!(staging_clean(&d));
    let kept = kept_packs(&d);
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert!(staging_clean(&d));
    assert_eq!(kept_packs(&d), kept, "nothing changes staging after apply returned");
}

#[tokio::test]
async fn http_fetcher_local_write_error_is_local_io() {
    let (url, _h) = serve(vec![Some(b"hello".to_vec())]).await;
    let t = tempfile::tempdir().unwrap();
    let blocker = t.path().join("file");
    std::fs::write(&blocker, b"x").unwrap();
    let f = HttpFetcher::with_delays(vec![Duration::ZERO; 3]).unwrap();
    let err = f.fetch(&url, &blocker.join("p"), &|_| {}).await.unwrap_err();
    assert!(err.downcast_ref::<launcher::update::LocalIo>().is_some(), "{err:#}");
}

// ---- resumable install (final review I1) ----

/// Like `MemFetcher`, but some URLs fail at once and the rest take a while, so the failure
/// lands while the other packs are still downloading.
struct SlowFetcher {
    inner: MemFetcher,
    fail: Mutex<Vec<String>>,
    expired: Mutex<Vec<String>>,
    delay: Duration,
}

impl SlowFetcher {
    fn new(b: &Build, delay: Duration) -> Self {
        SlowFetcher { inner: MemFetcher::new(b), fail: Mutex::default(), expired: Mutex::default(), delay }
    }
}

#[async_trait(?Send)]
impl Fetcher for SlowFetcher {
    async fn fetch(&self, url: &str, dest: &Path, progress: &dyn Fn(u64)) -> anyhow::Result<()> {
        if self.fail.lock().unwrap().iter().any(|u| u == url) {
            self.inner.calls.fetch_add(1, Ordering::SeqCst);
            anyhow::bail!("connection reset");
        }
        if self.expired.lock().unwrap().iter().any(|u| u == url) {
            self.inner.calls.fetch_add(1, Ordering::SeqCst);
            return Err(anyhow::Error::new(LinkExpired));
        }
        tokio::time::sleep(self.delay).await;
        self.inner.fetch(url, dest, progress).await
    }
}

async fn run_with(b: &Build, d: &DataDirs, f: &dyn Fetcher, full: bool) -> Result<Installed, UpdateError> {
    let p = mk_plan(b, d, full);
    apply(p, &b.manifest, d, f, &RealFs, &|_| {}).await
}

#[tokio::test]
async fn failed_pack_keeps_packs_in_flight_and_next_run_resumes() {
    let (_t, d) = dirs();
    let b = build("b1", V1);
    let bad = b.manifest.packs[1].id.clone();
    let f = SlowFetcher::new(&b, Duration::from_millis(200));
    f.fail.lock().unwrap().push(b.urls[&bad].clone());
    let err = run_with(&b, &d, &f, false).await.unwrap_err();
    assert!(matches!(err, UpdateError::Network(_)), "{err:?}");
    let mut want: Vec<String> =
        b.manifest.packs.iter().map(|p| p.id.clone()).filter(|id| *id != bad).collect();
    want.sort();
    assert_eq!(kept_packs(&d), want, "packs downloading when the other failed are kept");
    assert!(staging_clean(&d));
    assert!(installed::load(&d).unwrap().is_none(), "game/ untouched");

    // The next run downloads only the pack that failed.
    let f2 = MemFetcher::new(&b);
    run(&b, &d, &f2, &RealFs, false).await.unwrap();
    assert_eq!(f2.calls(), 1);
    assert_matches(&b, &d);
    assert!(staging_empty(&d), "kept packs are removed after a successful update");
}

#[tokio::test]
async fn crash_during_moves_downloads_nothing_again() {
    let (_t, d) = dirs();
    let b1 = build("b1", V1);
    run(&b1, &d, &MemFetcher::new(&b1), &RealFs, false).await.unwrap();
    let b2 = build("b2", &v2_all_changed());
    let faulty = FaultyFs { fail_on: Some(3), ..Default::default() };
    run(&b2, &d, &MemFetcher::new(&b2), &faulty, false).await.unwrap_err();
    let f = MemFetcher::new(&b2);
    run(&b2, &d, &f, &RealFs, false).await.unwrap();
    assert_eq!(f.calls(), 0, "verified packs from the interrupted run are reused");
    assert_matches(&b2, &d);
}

#[tokio::test]
async fn corrupt_kept_pack_is_downloaded_again() {
    let (_t, d) = dirs();
    let b = build("b1", V1);
    let id = b.manifest.packs[0].id.clone();
    std::fs::create_dir_all(d.staging.join("packs")).unwrap();
    let mut bytes = b.packs[&b.urls[&id]].clone();
    bytes[0] ^= 0xff; // right size, wrong content
    std::fs::write(d.staging.join("packs").join(&id), &bytes).unwrap();
    std::fs::write(d.staging.join("packs").join("stale-from-an-old-build"), b"x").unwrap();
    let f = MemFetcher::new(&b);
    run(&b, &d, &f, &RealFs, false).await.unwrap();
    assert_eq!(f.calls(), 3);
    assert_matches(&b, &d);
    assert!(staging_empty(&d));
}

#[test]
fn pending_file_with_the_right_content_is_not_downloaded() {
    let (_t, d) = dirs();
    let b = build("b1", V1);
    std::fs::create_dir_all(d.game.join("bin")).unwrap();
    std::fs::write(d.game.join("bin/kubache.exe"), b"exe-v1").unwrap();
    let m = &b.manifest.files[0];
    let mut files = std::collections::BTreeMap::new();
    files.insert(
        m.path.clone(),
        installed::InstalledFile { size: m.size, sha256: m.sha256.clone(), pending: true },
    );
    let inst = Installed { format: 1, build: String::new(), platform: Platform::WindowsX64, files };
    let p = plan(&b.manifest, &b.urls, Some(&inst), &d.game, false).unwrap();
    assert!(!p.write.iter().any(|w| w.path == "bin/kubache.exe"), "hashed, matches: kept");
    assert!(!p.packs.iter().any(|(pk, _)| pk.id == m.pack), "its pack is not downloaded");
    // Not recorded at all (installed.json lost) but the content matches: also kept.
    let p = plan(&b.manifest, &b.urls, None, &d.game, false).unwrap();
    assert!(!p.write.iter().any(|w| w.path == "bin/kubache.exe"));
}

#[tokio::test]
async fn expired_link_refreshes_once_and_resumes() {
    let (_t, d) = dirs();
    let b = build("b1", V1);
    let expired = b.manifest.packs[1].id.clone();
    let f = SlowFetcher::new(&b, Duration::from_millis(50));
    f.expired.lock().unwrap().push(b.urls[&expired].clone());
    // Fresh links: the same packs under new URLs.
    let mut fresh = HashMap::new();
    for (id, url) in &b.urls {
        let new = format!("{url}&fresh=1");
        let bytes = b.packs[url].clone();
        f.inner.packs.lock().unwrap().insert(new.clone(), bytes);
        fresh.insert(id.clone(), new);
    }
    let refreshes = AtomicUsize::new(0);
    let p = mk_plan(&b, &d, false);
    apply_refreshing(p, &b.manifest, &d, &f, &RealFs, &|_| {}, || {
        refreshes.fetch_add(1, Ordering::SeqCst);
        let fresh = fresh.clone();
        async move { Ok(fresh) }
    })
    .await
    .unwrap();
    assert_eq!(refreshes.load(Ordering::SeqCst), 1);
    // 3 packs + the one refused attempt: the two packs that finished were not fetched again.
    assert_eq!(f.inner.calls(), 4);
    assert_matches(&b, &d);
}

#[tokio::test]
async fn expired_link_twice_is_an_error() {
    let (_t, d) = dirs();
    let b = build("b1", V1);
    let f = SlowFetcher::new(&b, Duration::ZERO);
    for url in b.urls.values() {
        f.expired.lock().unwrap().push(url.clone());
    }
    let urls = b.urls.clone();
    let refreshes = AtomicUsize::new(0);
    let p = mk_plan(&b, &d, false);
    let err = apply_refreshing(p, &b.manifest, &d, &f, &RealFs, &|_| {}, || {
        refreshes.fetch_add(1, Ordering::SeqCst);
        let urls = urls.clone();
        async move { Ok(urls) }
    })
    .await
    .unwrap_err();
    assert!(matches!(err, UpdateError::LinkExpired), "{err:?}");
    assert_eq!(refreshes.load(Ordering::SeqCst), 1);
}

async fn serve_status(status: &str) -> (String, tokio::task::JoinHandle<()>) {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    let status = status.to_string();
    let h = tokio::spawn(async move {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let (mut s, _) = l.accept().await.unwrap();
        let mut buf = [0u8; 2048];
        let _ = s.read(&mut buf).await;
        let head = format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        let _ = s.write_all(head.as_bytes()).await;
        // The listener is dropped here: a retry would get "connection refused", not a 403.
    });
    (format!("http://{addr}/pack?X-Amz-Signature=secret"), h)
}

#[tokio::test]
async fn http_403_is_link_expired_without_retry() {
    let (url, h) = serve_status("403 Forbidden").await;
    let t = tempfile::tempdir().unwrap();
    let f = HttpFetcher::with_delays(vec![Duration::ZERO; 3]).unwrap();
    let err = f.fetch(&url, &t.path().join("p"), &|_| {}).await.unwrap_err();
    h.await.unwrap();
    assert!(err.downcast_ref::<LinkExpired>().is_some(), "{err:#}");
    assert!(!format!("{err:#}").contains("secret"));
}

#[test]
fn retry_backoff_is_exponential_over_about_a_minute() {
    let total: Duration = RETRY_DELAYS.iter().sum();
    assert!(total >= Duration::from_secs(50) && total <= Duration::from_secs(75), "{total:?}");
    assert!(RETRY_DELAYS.len() >= 5);
    assert!(RETRY_DELAYS.windows(2).all(|w| w[1] > w[0]));
}

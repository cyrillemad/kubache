use async_trait::async_trait;
use dist_format::{LauncherRelease, Platform, ReleaseFile, sha256_hex};
use launcher::DataDirs;
use launcher::selfupdate::{
    LocationProblem, SelfUpdate, UPDATED_TO_ENV, decide, download_and_verify, extract_binary,
    extract_binary_capped, guard_blocks, is_translocated, location_problem,
};
use launcher::update::Fetcher;
use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;

const ENTRY: &str = "Kubache.app/Contents/MacOS/kubache-launcher";

fn release(latest: &str, min: &str, p: Platform, bytes: &[u8]) -> LauncherRelease {
    let mut files = BTreeMap::new();
    files.insert(
        p,
        ReleaseFile { key: "launcher/x".into(), sha256: sha256_hex(bytes), size: bytes.len() as u64 },
    );
    LauncherRelease { format: 1, latest: latest.into(), min: min.into(), files }
}

fn url() -> Option<String> {
    Some("https://example.invalid/x?sig=secret".into())
}

#[test]
fn decide_newer_optional() {
    let r = release("0.2.0", "0.1.0", Platform::WindowsX64, b"x");
    match decide("0.1.5", &r, Platform::WindowsX64, url()).unwrap() {
        SelfUpdate::Update { version, required, .. } => {
            assert_eq!(version, "0.2.0");
            assert!(!required);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn decide_below_min_required() {
    let r = release("0.3.0", "0.2.0", Platform::WindowsX64, b"x");
    match decide("0.1.0", &r, Platform::WindowsX64, url()).unwrap() {
        SelfUpdate::Update { required, .. } => assert!(required),
        other => panic!("{other:?}"),
    }
}

#[test]
fn decide_same_up_to_date() {
    let r = release("0.1.0", "0.1.0", Platform::WindowsX64, b"x");
    assert!(matches!(decide("0.1.0", &r, Platform::WindowsX64, url()).unwrap(), SelfUpdate::UpToDate));
}

#[test]
fn never_downgrade() {
    let r = release("0.1.0", "0.0.1", Platform::WindowsX64, b"x");
    assert!(matches!(decide("0.2.0", &r, Platform::WindowsX64, url()).unwrap(), SelfUpdate::UpToDate));
}

#[test]
fn semver_not_string_compare() {
    let r = release("0.10.0", "0.1.0", Platform::WindowsX64, b"x");
    assert!(matches!(decide("0.9.0", &r, Platform::WindowsX64, url()).unwrap(), SelfUpdate::Update { .. }));
}

#[test]
fn invalid_versions_are_errors() {
    let r = release("0.2.0", "0.1.0", Platform::WindowsX64, b"x");
    assert!(decide("nope", &r, Platform::WindowsX64, url()).is_err());
    let r = release("zzz", "0.1.0", Platform::WindowsX64, b"x");
    assert!(decide("0.1.0", &r, Platform::WindowsX64, url()).is_err());
    let r = release("0.2.0", "?", Platform::WindowsX64, b"x");
    assert!(decide("0.1.0", &r, Platform::WindowsX64, url()).is_err());
}

#[test]
fn missing_platform_file_is_error() {
    let r = release("0.2.0", "0.1.0", Platform::WindowsX64, b"x");
    assert!(decide("0.1.0", &r, Platform::MacosArm64, url()).is_err());
    let r = release("0.2.0", "0.1.0", Platform::WindowsX64, b"x");
    assert!(decide("0.1.0", &r, Platform::WindowsX64, None).is_err());
}

fn mac_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    for (name, data) in entries {
        w.start_file(*name, opts).unwrap();
        w.write_all(data).unwrap();
    }
    w.finish().unwrap().into_inner()
}

#[test]
fn mac_zip_extracts_binary() {
    let dir = tempfile::tempdir().unwrap();
    let z = dir.path().join("l.zip");
    std::fs::write(&z, mac_zip(&[("Kubache.app/Contents/Info.plist", b"plist"), (ENTRY, b"BINARY")])).unwrap();
    let out = dir.path().join("out");
    extract_binary(&z, Platform::MacosArm64, &out).unwrap();
    assert_eq!(std::fs::read(&out).unwrap(), b"BINARY");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2, "nothing else is extracted");
}

#[test]
fn zip_without_entry_is_error() {
    let dir = tempfile::tempdir().unwrap();
    let z = dir.path().join("l.zip");
    std::fs::write(&z, mac_zip(&[("Kubache.app/Contents/MacOS/other", b"x"), ("../evil", b"x")])).unwrap();
    let out = dir.path().join("out");
    assert!(extract_binary(&z, Platform::MacosArm64, &out).is_err());
    assert!(!out.exists());
}

#[test]
fn zip_entry_size_capped() {
    let dir = tempfile::tempdir().unwrap();
    let z = dir.path().join("l.zip");
    std::fs::write(&z, mac_zip(&[(ENTRY, &[7u8; 5000])])).unwrap();
    let out = dir.path().join("out");
    assert!(extract_binary_capped(&z, Platform::MacosArm64, &out, 1000).is_err());
    assert!(!out.exists(), "partial output removed");
    extract_binary_capped(&z, Platform::MacosArm64, &out, 5000).unwrap();
    assert_eq!(std::fs::metadata(&out).unwrap().len(), 5000);
}

#[test]
fn plain_file_copied_on_windows() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("a.exe");
    std::fs::write(&src, b"EXE").unwrap();
    let out = dir.path().join("b.exe");
    extract_binary(&src, Platform::WindowsX64, &out).unwrap();
    assert_eq!(std::fs::read(&out).unwrap(), b"EXE");
}

struct Fake(Vec<u8>);

#[async_trait(?Send)]
impl Fetcher for Fake {
    async fn fetch(&self, _url: &str, dest: &Path, progress: &dyn Fn(u64)) -> anyhow::Result<()> {
        std::fs::write(dest, &self.0)?;
        progress(self.0.len() as u64);
        Ok(())
    }
}

fn update_for(p: Platform, bytes: &[u8], size_override: Option<u64>) -> SelfUpdate {
    let r = release("0.2.0", "0.1.0", p, bytes);
    let mut file = r.files[&p].clone();
    if let Some(s) = size_override {
        file.size = s;
    }
    SelfUpdate::Update { version: "0.2.0".into(), file, url: "https://example.invalid/x".into(), required: false }
}

#[tokio::test(flavor = "current_thread")]
async fn download_verifies_and_returns_binary() {
    let root = tempfile::tempdir().unwrap();
    let d = DataDirs::at(root.path());
    let u = update_for(Platform::WindowsX64, b"NEWEXE", None);
    let p = download_and_verify(&u, &Fake(b"NEWEXE".to_vec()), &d, Platform::WindowsX64).await.unwrap();
    assert!(p.starts_with(&d.staging));
    assert_eq!(std::fs::read(&p).unwrap(), b"NEWEXE");
}

#[tokio::test(flavor = "current_thread")]
async fn sha_mismatch_rejected() {
    let root = tempfile::tempdir().unwrap();
    let d = DataDirs::at(root.path());
    let u = update_for(Platform::WindowsX64, b"NEWEXE", None);
    // same length, different content
    let err = download_and_verify(&u, &Fake(b"EVILEX".to_vec()), &d, Platform::WindowsX64).await;
    assert!(err.is_err());
    assert_eq!(std::fs::read_dir(&d.staging).map(|r| r.count()).unwrap_or(0), 0, "staging cleaned");
}

#[tokio::test(flavor = "current_thread")]
async fn size_mismatch_rejected() {
    let root = tempfile::tempdir().unwrap();
    let d = DataDirs::at(root.path());
    let u = update_for(Platform::WindowsX64, b"NEWEXE", Some(99));
    assert!(download_and_verify(&u, &Fake(b"NEWEXE".to_vec()), &d, Platform::WindowsX64).await.is_err());
}

#[tokio::test(flavor = "current_thread")]
async fn mac_download_extracts() {
    let root = tempfile::tempdir().unwrap();
    let d = DataDirs::at(root.path());
    let z = mac_zip(&[(ENTRY, b"MACBIN")]);
    let u = update_for(Platform::MacosArm64, &z, None);
    let p = download_and_verify(&u, &Fake(z), &d, Platform::MacosArm64).await.unwrap();
    assert_eq!(std::fs::read(&p).unwrap(), b"MACBIN");
}

#[test]
fn loop_guard_logic() {
    // `update_for` offers 0.2.0. The env var holds the version the previous process installed.
    let up = update_for(Platform::WindowsX64, b"x", None);
    // Just installed 0.2.0 and still offered 0.2.0: the installed binary is not 0.2.0.
    assert!(guard_blocks(Some("0.2.0"), &up));
    // Installed 0.1.5 earlier in this process's life, now a different (later) release: allowed.
    assert!(!guard_blocks(Some("0.1.5"), &up));
    assert!(!guard_blocks(None, &up));
    assert!(!guard_blocks(Some("0.2.0"), &SelfUpdate::UpToDate));
    assert_eq!(UPDATED_TO_ENV, "KUBACHE_SELF_UPDATED_TO");
}

#[test]
fn app_translocation_is_detected_from_the_path() {
    let translocated = Path::new(
        "/private/var/folders/xy/abc/T/AppTranslocation/1A2B3C4D-0000/d/Kubache.app/Contents/MacOS/kubache-launcher",
    );
    assert!(is_translocated(translocated));
    assert_eq!(location_problem(translocated), Some(LocationProblem::Translocated));
    assert!(!is_translocated(Path::new("/Applications/Kubache.app/Contents/MacOS/kubache-launcher")));
    assert!(!is_translocated(Path::new("/Users/t/Downloads/Kubache.app/Contents/MacOS/kubache-launcher")));
}

#[test]
fn writable_folder_has_no_location_problem() {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("Пользователь Тест").join("kubache-launcher.exe");
    std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
    std::fs::write(&exe, b"exe").unwrap();
    assert_eq!(location_problem(&exe), None);
    // The write probe leaves nothing behind.
    assert_eq!(std::fs::read_dir(exe.parent().unwrap()).unwrap().count(), 1);
    // A folder that cannot be written to (here: does not exist) is a problem.
    assert_eq!(
        location_problem(&dir.path().join("missing").join("kubache-launcher.exe")),
        Some(LocationProblem::ReadOnly)
    );
}

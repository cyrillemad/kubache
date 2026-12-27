use dist_format::{Manifest, OwnerKey, Platform, Signed, s3_keys};
use ed25519_dalek::SigningKey;
use kubache_publish::{DirStore, publish_build};
use std::path::{Path, PathBuf};

fn write(root: &Path, rel: &str, bytes: &[u8]) {
    let p = rel.split('/').fold(root.to_path_buf(), |p, c| p.join(c));
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, bytes).unwrap();
}

/// Deterministic, poorly compressible filler.
fn noise(len: usize, seed: u8) -> Vec<u8> {
    let mut x = seed as u32 | 0x100;
    (0..len)
        .map(|_| {
            x = x.wrapping_mul(1664525).wrapping_add(1013904223);
            (x >> 24) as u8
        })
        .collect()
}

fn tree(dir: &Path, launcher: &str) {
    write(dir, launcher, &noise(2 << 20, 1));
    write(dir, "bin/lib/native.so", b"so");
    write(dir, "bin/lib/native.dylib", b"dylib");
    write(dir, "resources/a/b/one.txt", b"one");
    write(dir, "resources/a/b/two.txt", b"two");
    write(dir, "resources/c/d/three.txt", b"three");
    write(dir, "home/jars/x.jar", b"jar");
}

fn key() -> SigningKey {
    SigningKey::from_bytes(&[7u8; 32])
}

fn load(store_dir: &Path, build: &str, p: Platform) -> Manifest {
    let owner = OwnerKey { id: "k1".into(), key: key().verifying_key() };
    let bytes = std::fs::read(store_dir.join(s3_keys::manifest(build, p))).unwrap();
    let signed: Signed = serde_json::from_slice(&bytes).unwrap();
    signed.verify(&[owner]).unwrap()
}

struct Env {
    _tmp: tempfile::TempDir,
    store_dir: PathBuf,
    store: DirStore,
    win: PathBuf,
    mac: PathBuf,
}

fn env() -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let win = tmp.path().join("win");
    let mac = tmp.path().join("mac");
    tree(&win, "bin/kubache.exe");
    tree(&mac, "bin/kubache");
    let store_dir = tmp.path().join("store");
    let store = DirStore { root: store_dir.clone() };
    Env { _tmp: tmp, store_dir, store, win, mac }
}

fn publish(e: &Env, build: &str, trees: &[(Platform, PathBuf)]) -> kubache_publish::BuildReport {
    publish_build(&e.store, &key(), "k1", build, trees, false).unwrap()
}

#[test]
fn second_publish_reuses_everything() {
    let e = env();
    let t = [(Platform::WindowsX64, e.win.clone())];
    let first = publish(&e, "b1", &t);
    assert!(first.packs_uploaded > 0);
    let second = publish(&e, "b2", &t);
    assert_eq!(second.packs_uploaded, 0);
    assert_eq!(second.packs_reused, first.packs_uploaded);
}

#[test]
fn changed_binary_uploads_one_pack() {
    let e = env();
    let t = [(Platform::WindowsX64, e.win.clone())];
    publish(&e, "b1", &t);
    write(&e.win, "bin/kubache.exe", &noise(2 << 20, 2));
    let r = publish(&e, "b2", &t);
    assert_eq!(r.packs_uploaded, 1);
}

#[test]
fn resources_shared_across_platforms() {
    let e = env();
    publish(
        &e,
        "b1",
        &[(Platform::WindowsX64, e.win.clone()), (Platform::MacosArm64, e.mac.clone())],
    );
    let w = load(&e.store_dir, "b1", Platform::WindowsX64);
    let l = load(&e.store_dir, "b1", Platform::MacosArm64);
    let res = |m: &Manifest| -> Vec<(String, String)> {
        m.files
            .iter()
            .filter(|f| f.path.starts_with("resources/"))
            .map(|f| (f.path.clone(), f.pack.clone()))
            .collect()
    };
    assert!(!res(&w).is_empty());
    assert_eq!(res(&w), res(&l));
}

#[test]
fn manifest_signed_and_valid() {
    let e = env();
    publish(&e, "b1", &[(Platform::WindowsX64, e.win.clone())]);
    let m = load(&e.store_dir, "b1", Platform::WindowsX64);
    m.validate().unwrap();
    assert_eq!(m.launch, "bin/kubache.exe");
    assert_eq!(m.build, "b1");
    assert!(m.files.iter().all(|f| !f.exec));
    for p in &m.packs {
        assert!(e.store_dir.join(s3_keys::pack(&p.id)).is_file());
    }
}

#[test]
fn macos_exec_flags() {
    let e = env();
    publish(&e, "b1", &[(Platform::MacosArm64, e.mac.clone())]);
    let m = load(&e.store_dir, "b1", Platform::MacosArm64);
    let exec = |p: &str| m.files.iter().find(|f| f.path == p).unwrap().exec;
    assert!(exec("bin/kubache"));
    assert!(!exec("bin/lib/native.so"));
    assert!(exec("bin/lib/native.dylib"));
    assert!(!exec("resources/a/b/one.txt"));
    assert_eq!(m.launch, "bin/kubache");
}

#[test]
fn missing_launch_file_fails_before_upload() {
    let e = env();
    std::fs::remove_file(e.win.join("bin").join("kubache.exe")).unwrap();
    let r = publish_build(&e.store, &key(), "k1", "b1", &[(Platform::WindowsX64, e.win.clone())], false);
    assert!(r.is_err());
    assert!(!e.store_dir.exists());
}

#[test]
fn later_invalid_platform_uploads_nothing() {
    let e = env();
    std::fs::remove_file(e.mac.join("bin").join("kubache")).unwrap();
    let r = publish_build(
        &e.store,
        &key(),
        "k1",
        "b1",
        &[(Platform::WindowsX64, e.win.clone()), (Platform::MacosArm64, e.mac.clone())],
        false,
    );
    assert!(r.is_err());
    assert!(!e.store_dir.exists());
}

// Windows cannot create such a name; elsewhere a backslash is a legal file name.
#[cfg(unix)]
#[test]
fn unsafe_path_fails_before_upload() {
    let e = env();
    write(&e.win, "resources/bad\\name.txt", b"x");
    let r = publish_build(&e.store, &key(), "k1", "b1", &[(Platform::WindowsX64, e.win.clone())], false);
    assert!(r.is_err());
    assert!(!e.store_dir.exists());
}

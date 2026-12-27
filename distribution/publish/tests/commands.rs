use dist_format::{
    ChannelPointer, GateAddr, Gates, LauncherRelease, Manifest, OwnerKey, Platform, Signed, s3_keys,
};
use ed25519_dalek::SigningKey;
use kubache_publish::{
    DirStore, ObjectStore, channel_state, flip, flip_and_prune, keygen, launcher_version, list_builds, prune, publish_build,
    publish_gates, publish_launcher,
};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

fn write(root: &Path, rel: &str, bytes: &[u8]) {
    let p = rel.split('/').fold(root.to_path_buf(), |p, c| p.join(c));
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, bytes).unwrap();
}

fn noise(len: usize, seed: u8) -> Vec<u8> {
    let mut x = seed as u32 | 0x100;
    (0..len)
        .map(|_| {
            x = x.wrapping_mul(1664525).wrapping_add(1013904223);
            (x >> 24) as u8
        })
        .collect()
}

fn key() -> SigningKey {
    SigningKey::from_bytes(&[7u8; 32])
}

fn owner() -> Vec<OwnerKey> {
    vec![OwnerKey { id: "k1".into(), key: key().verifying_key() }]
}

fn launcher_of(p: Platform) -> &'static str {
    if p == Platform::WindowsX64 { "bin/kubache.exe" } else { "bin/kubache" }
}

struct Env {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    store: DirStore,
    trees: Vec<(Platform, PathBuf)>,
}

fn env() -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let mut trees = Vec::new();
    for &p in Platform::RELEASED {
        let dir = tmp.path().join(p.as_str());
        write(&dir, launcher_of(p), &noise(2 << 20, 1));
        write(&dir, "resources/a/one.txt", b"one");
        write(&dir, "resources/b/two.txt", b"two");
        trees.push((p, dir));
    }
    let root = tmp.path().join("store");
    let store = DirStore { root: root.clone() };
    Env { _tmp: tmp, root, store, trees }
}

fn build(e: &Env, id: &str) {
    publish_build(&e.store, &key(), "k1", id, &e.trees, false).unwrap();
}

// ---- final review I3: never overwrite a published build ----

#[test]
fn build_refuses_an_existing_id_unless_forced() {
    let e = env();
    build(&e, "b1");
    let err = publish_build(&e.store, &key(), "k1", "b1", &e.trees, false).unwrap_err();
    let msg = format!("{err:#}");
    assert!(msg.contains("b1") && msg.contains("--force"), "{msg}");
    // Not live: --force may overwrite it.
    write(&e.trees[0].1, "resources/a/one.txt", b"one, changed");
    publish_build(&e.store, &key(), "k1", "b1", &e.trees, true).unwrap();
}

#[test]
fn build_refuses_the_live_id_even_when_forced() {
    let e = env();
    build(&e, "b1");
    flip(&e.store, &key(), "k1", "alpha", "b1").unwrap();
    let before: Vec<Vec<u8>> = Platform::RELEASED
        .iter()
        .map(|&p| e.store.get(&s3_keys::manifest("b1", p)).unwrap().unwrap())
        .collect();
    let packs_before = e.store.list("packs/").unwrap();
    write(&e.trees[0].1, "resources/a/one.txt", b"one, changed");
    for force in [false, true] {
        let err = publish_build(&e.store, &key(), "k1", "b1", &e.trees, force).unwrap_err();
        let msg = format!("{err:#}");
        assert!(msg.contains("channels/alpha/"), "{msg}");
    }
    let after: Vec<Vec<u8>> = Platform::RELEASED
        .iter()
        .map(|&p| e.store.get(&s3_keys::manifest("b1", p)).unwrap().unwrap())
        .collect();
    assert_eq!(before, after, "live manifests untouched");
    assert_eq!(e.store.list("packs/").unwrap(), packs_before, "nothing uploaded");
}

#[test]
fn list_builds_lists_build_ids() {
    let e = env();
    assert!(list_builds(&e.store).unwrap().is_empty());
    build(&e, "2026-12-14.2");
    build(&e, "2026-12-14.10");
    assert_eq!(list_builds(&e.store).unwrap(), vec!["2026-12-14.10".to_string(), "2026-12-14.2".to_string()]);
}

#[test]
fn flip_refuses_a_build_with_a_missing_pack() {
    let e = env();
    build(&e, "b1");
    let pack = e.store.list("packs/").unwrap().remove(0);
    e.store.delete(&pack).unwrap();
    let err = flip(&e.store, &key(), "k1", "alpha", "b1").unwrap_err();
    assert!(format!("{err:#}").contains(&pack), "{err:#}");
    assert!(e.store.list("channels/").unwrap().is_empty(), "no pointer written");
}

// ---- final review I2: the published launcher version is the binary's ----

#[test]
fn launcher_version_comes_from_the_version_file() {
    let e = env();
    let files = launcher_files(e._tmp.path(), 1);
    // No VERSION next to the files: --version is required.
    assert!(launcher_version(None, &files).is_err());
    assert_eq!(launcher_version(Some("0.3.0"), &files).unwrap(), "0.3.0");
    // package.py writes VERSION next to each platform's file.
    for (_, f) in &files {
        std::fs::write(f.parent().unwrap().join("VERSION"), "0.1.0\n").unwrap();
    }
    assert_eq!(launcher_version(None, &files).unwrap(), "0.1.0");
    assert_eq!(launcher_version(Some("0.1.0"), &files).unwrap(), "0.1.0");
    let err = launcher_version(Some("0.1.1"), &files).unwrap_err();
    let msg = format!("{err:#}");
    assert!(msg.contains("0.1.1") && msg.contains("0.1.0"), "{msg}");
}

#[test]
fn launcher_version_files_must_agree() {
    let e = env();
    let a = e._tmp.path().join("a");
    let b = e._tmp.path().join("b");
    let mut files = Vec::new();
    for (dir, p, v) in [(&a, Platform::WindowsX64, "0.1.0"), (&b, Platform::MacosArm64, "0.2.0")] {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join("VERSION"), v).unwrap();
        std::fs::write(dir.join("bin"), [1u8]).unwrap();
        files.push((p, dir.join("bin")));
    }
    let err = launcher_version(None, &files).unwrap_err();
    assert!(format!("{err:#}").contains("0.2.0"), "{err:#}");
}

/// package.py built Windows (fresh VERSION) but failed for mac and left an old `Kubache.zip`
/// without one: that old binary must not ship under the new version.
#[test]
fn launcher_version_refuses_partial_coverage() {
    let e = env();
    let win = e._tmp.path().join("windows-x64");
    let mac = e._tmp.path().join("macos-arm64");
    for d in [&win, &mac] {
        std::fs::create_dir_all(d).unwrap();
    }
    std::fs::write(win.join("kubache-launcher.exe"), [1u8]).unwrap();
    std::fs::write(mac.join("Kubache.zip"), [2u8]).unwrap();
    std::fs::write(win.join("VERSION"), "0.2.0\n").unwrap();
    let files = vec![
        (Platform::WindowsX64, win.join("kubache-launcher.exe")),
        (Platform::MacosArm64, mac.join("Kubache.zip")),
    ];
    for cli in [None, Some("0.2.0")] {
        let err = launcher_version(cli, &files).unwrap_err();
        let msg = format!("{err:#}");
        assert!(msg.contains("Kubache.zip") && msg.contains("VERSION"), "{cli:?}: {msg}");
    }
    // Once mac has its VERSION too (and it agrees), the version is accepted.
    std::fs::write(mac.join("VERSION"), "0.2.0").unwrap();
    assert_eq!(launcher_version(None, &files).unwrap(), "0.2.0");
    assert_eq!(launcher_version(Some("0.2.0"), &files).unwrap(), "0.2.0");
    // A stale VERSION that disagrees is refused as before.
    std::fs::write(mac.join("VERSION"), "0.1.0").unwrap();
    assert!(launcher_version(None, &files).is_err());
}

fn load<T: serde::de::DeserializeOwned>(store: &DirStore, k: &str) -> T {
    let bytes = store.get(k).unwrap().unwrap_or_else(|| panic!("missing {k}"));
    let signed: Signed = serde_json::from_slice(&bytes).unwrap();
    signed.verify(&owner()).unwrap()
}

fn pack_keys(e: &Env, id: &str) -> BTreeSet<String> {
    let mut s = BTreeSet::new();
    for &p in Platform::RELEASED {
        let m: Manifest = load(&e.store, &s3_keys::manifest(id, p));
        for pk in m.packs {
            s.insert(s3_keys::pack(&pk.id));
        }
    }
    s
}

#[test]
fn flip_writes_verifiable_pointer() {
    let e = env();
    build(&e, "b1");
    flip(&e.store, &key(), "k1", "alpha", "b1").unwrap();
    for &p in Platform::RELEASED {
        let ptr: ChannelPointer = load(&e.store, &s3_keys::channel("alpha", p));
        assert_eq!(ptr.format, 1);
        assert_eq!(ptr.channel, "alpha");
        assert_eq!(ptr.platform, p);
        assert_eq!(ptr.build, "b1");
    }
}

#[test]
fn flip_refuses_missing_manifest() {
    let e = env();
    build(&e, "b1");
    e.store.delete(&s3_keys::manifest("b1", Platform::MacosArm64)).unwrap();
    let err = flip(&e.store, &key(), "k1", "alpha", "b1").unwrap_err();
    assert!(format!("{err:#}").contains("macos-arm64"), "{err:#}");
    for &p in Platform::RELEASED {
        assert!(!e.store.exists(&s3_keys::channel("alpha", p)).unwrap(), "nothing flipped");
    }
}

fn two_builds_flipped(e: &Env) {
    build(e, "b1");
    write(&e.trees[0].1, "bin/kubache.exe", &noise(2 << 20, 2));
    build(e, "b2");
    flip(&e.store, &key(), "k1", "alpha", "b2").unwrap();
    e.store.put(s3_keys::LATEST, b"latest", false).unwrap();
    e.store.put(s3_keys::GATES, b"gates", true).unwrap();
}

#[test]
fn prune_keep_1_keeps_only_current() {
    let e = env();
    build(&e, "b1");
    let first = pack_keys(&e, "b1");
    write(&e.trees[0].1, "bin/kubache.exe", &noise(2 << 20, 2));
    build(&e, "b2");
    flip(&e.store, &key(), "k1", "alpha", "b2").unwrap();
    e.store.put(s3_keys::LATEST, b"latest", false).unwrap();
    e.store.put(s3_keys::GATES, b"gates", true).unwrap();
    let second = pack_keys(&e, "b2");
    let b1_manifest = s3_keys::manifest("b1", Platform::MacosArm64);

    let report = prune(&e.store, &owner(), "alpha", "b2", 1, false).unwrap();

    for &p in Platform::RELEASED {
        assert!(!e.store.exists(&s3_keys::manifest("b1", p)).unwrap());
        assert!(e.store.exists(&s3_keys::manifest("b2", p)).unwrap());
        assert!(e.store.exists(&s3_keys::channel("alpha", p)).unwrap());
    }
    assert!(report.deleted.contains(&b1_manifest));
    for k in second.iter() {
        assert!(e.store.exists(k).unwrap(), "pack of the current build must stay: {k}");
    }
    let only_first: Vec<_> = first.difference(&second).collect();
    let shared: Vec<_> = first.intersection(&second).collect();
    assert!(!only_first.is_empty() && !shared.is_empty());
    for k in only_first {
        assert!(!e.store.exists(k).unwrap(), "old unique pack must go: {k}");
        assert!(report.deleted.contains(k));
    }
    assert_eq!(report.kept_packs, second.len());
    assert!(e.store.exists(s3_keys::LATEST).unwrap());
    assert!(e.store.exists(s3_keys::GATES).unwrap());
}

#[test]
fn prune_dry_run_deletes_nothing() {
    let e = env();
    two_builds_flipped(&e);
    let before = e.store.list("").unwrap();
    let report = prune(&e.store, &owner(), "alpha", "b2", 1, true).unwrap();
    assert!(!report.deleted.is_empty());
    assert_eq!(e.store.list("").unwrap(), before);
}

#[test]
fn prune_refuses_when_current_manifest_missing() {
    let e = env();
    build(&e, "b1");
    let err = prune(&e.store, &owner(), "alpha", "nope", 3, false).unwrap_err();
    assert!(format!("{err:#}").contains("alpha"), "{err:#}");
    assert!(e.store.exists(&s3_keys::manifest("b1", Platform::MacosArm64)).unwrap());
}

/// Two flipped-to-b2 builds; returns every key in the store.
fn setup_b2() -> Env {
    let e = env();
    two_builds_flipped(&e);
    e
}

fn assert_untouched(e: &Env, before: &[String]) {
    assert_eq!(e.store.list("").unwrap(), before, "nothing may be deleted");
}

fn bad_prune(e: &Env) -> String {
    let before = e.store.list("").unwrap();
    let err = prune(&e.store, &owner(), "alpha", "b2", 1, false).unwrap_err();
    assert_untouched(e, &before);
    format!("{err:#}")
}

#[test]
fn prune_aborts_on_unparsable_manifest() {
    let e = setup_b2();
    e.store.put(&s3_keys::manifest("b2", Platform::MacosArm64), b"not json", false).unwrap();
    let msg = bad_prune(&e);
    assert!(msg.contains("macos-arm64"), "{msg}");
}

#[test]
fn prune_aborts_on_empty_pack_manifest() {
    let e = setup_b2();
    let k = s3_keys::manifest("b2", Platform::MacosArm64);
    let mut m: Manifest = load(&e.store, &k);
    m.packs.clear();
    m.files.clear();
    m.launch = String::new();
    let json = serde_json::to_vec(&dist_format::sign(&m, &key(), "k1")).unwrap();
    e.store.put(&k, &json, false).unwrap();
    bad_prune(&e);
}

#[test]
fn prune_aborts_on_unsigned_or_wrong_build_manifest() {
    // Signed by another key.
    let e = setup_b2();
    let k = s3_keys::manifest("b2", Platform::MacosArm64);
    let m: Manifest = load(&e.store, &k);
    let other = SigningKey::from_bytes(&[9u8; 32]);
    let json = serde_json::to_vec(&dist_format::sign(&m, &other, "k1")).unwrap();
    e.store.put(&k, &json, false).unwrap();
    let msg = bad_prune(&e);
    assert!(msg.contains("verifying"), "{msg}");

    // Correctly signed but describing another build.
    let e = setup_b2();
    let mut m: Manifest = load(&e.store, &k);
    m.build = "b9".into();
    let json = serde_json::to_vec(&dist_format::sign(&m, &key(), "k1")).unwrap();
    e.store.put(&k, &json, false).unwrap();
    let msg = bad_prune(&e);
    assert!(msg.contains("b9"), "{msg}");
}

#[test]
fn prune_prefix_b1_1_vs_b1_10() {
    let e = env();
    build(&e, "b1.1");
    write(&e.trees[0].1, "bin/kubache.exe", &noise(2 << 20, 2));
    build(&e, "b1.10");
    flip(&e.store, &key(), "k1", "alpha", "b1.10").unwrap();
    let report = prune(&e.store, &owner(), "alpha", "b1.10", 1, false).unwrap();
    for &p in Platform::RELEASED {
        assert!(e.store.exists(&s3_keys::manifest("b1.10", p)).unwrap());
        assert!(!e.store.exists(&s3_keys::manifest("b1.1", p)).unwrap());
    }
    assert!(report.deleted.iter().any(|k| k.starts_with("builds/b1.1/")));
    // The other way round: keeping b1.1 must delete all of b1.10 (b1.10 is live already and
    // cannot be published again).
    build(&e, "b1.1");
    flip(&e.store, &key(), "k1", "alpha", "b1.1").unwrap();
    prune(&e.store, &owner(), "alpha", "b1.1", 1, false).unwrap();
    assert!(e.store.exists(&s3_keys::manifest("b1.1", Platform::MacosArm64)).unwrap());
    assert!(!e.store.exists(&s3_keys::manifest("b1.10", Platform::MacosArm64)).unwrap());
}

#[test]
fn prune_refuses_when_pointer_names_other_build() {
    let e = setup_b2();
    let before = e.store.list("").unwrap();
    // Channel points at b2; asking to keep b1 must be refused.
    let err = prune(&e.store, &owner(), "alpha", "b1", 3, false).unwrap_err();
    assert!(format!("{err:#}").contains("refusing"), "{err:#}");
    assert_untouched(&e, &before);
}

#[test]
fn dry_run_runs_flip_checks() {
    let e = env();
    build(&e, "b1");
    // Valid dry run: reports, writes and deletes nothing, no pointers.
    let before = e.store.list("").unwrap();
    flip_and_prune(&e.store, &key(), "k1", "alpha", "b1", Some(3), true).unwrap();
    assert_untouched(&e, &before);
    // Same failures as a real flip.
    e.store.put(&s3_keys::manifest("b1", Platform::MacosArm64), b"junk", false).unwrap();
    assert!(flip_and_prune(&e.store, &key(), "k1", "alpha", "b1", Some(3), true).is_err());
    assert!(flip_and_prune(&e.store, &key(), "k1", "alpha", "../x", Some(3), true).is_err());
    assert!(flip_and_prune(&e.store, &key(), "k1", "alpha", "missing", Some(3), true).is_err());
}

#[test]
fn ids_are_validated() {
    assert!(kubache_publish::check_id("build", "b1.2_x-3").is_ok());
    for bad in ["", "..", "a/b", "a b", "a+b", "é"] {
        assert!(kubache_publish::check_id("build", bad).is_err(), "{bad:?}");
    }
}

fn launcher_files(dir: &Path, tag: u8) -> Vec<(Platform, PathBuf)> {
    Platform::RELEASED
        .iter()
        .copied()
        .map(|p| {
            let f = dir.join(format!("launcher-{}", p.as_str()));
            std::fs::write(&f, [tag, p as u8]).unwrap();
            (p, f)
        })
        .collect()
}

#[test]
fn launcher_removes_old_versions() {
    let e = env();
    let files = launcher_files(e._tmp.path(), 1);
    publish_launcher(&e.store, &key(), "k1", "0.1.0", "0.1.0", &files).unwrap();
    let files2 = launcher_files(e._tmp.path(), 2);
    publish_launcher(&e.store, &key(), "k1", "0.2.0", "0.1.0", &files2).unwrap();

    let rel: LauncherRelease = load(&e.store, s3_keys::LATEST);
    assert_eq!(rel.latest, "0.2.0");
    assert_eq!(rel.min, "0.1.0");
    assert_eq!(rel.files.len(), 2);
    for (p, rf) in &rel.files {
        assert!(rf.key.starts_with(&format!("launcher/{}/0.2.0/", p.as_str())), "{}", rf.key);
        let bytes = e.store.get(&rf.key).unwrap().unwrap();
        assert_eq!(bytes.len() as u64, rf.size);
        assert_eq!(dist_format::sha256_hex(&bytes), rf.sha256);
    }
    let all = e.store.list("launcher/").unwrap();
    assert!(all.iter().all(|k| k == s3_keys::LATEST || k.contains("/0.2.0/")), "{all:?}");
    assert_eq!(all.len(), 3);
}

#[test]
fn launcher_requires_released_platforms() {
    let e = env();
    let mut files = launcher_files(e._tmp.path(), 1);
    files.pop();
    let err = publish_launcher(&e.store, &key(), "k1", "0.1.0", "0.1.0", &files).unwrap_err();
    assert!(format!("{err:#}").contains("macos-arm64"), "{err:#}");
    assert!(e.store.list("launcher/").unwrap().is_empty());
}

#[test]
fn launcher_rejects_min_above_latest() {
    let e = env();
    let files = launcher_files(e._tmp.path(), 1);
    assert!(publish_launcher(&e.store, &key(), "k1", "0.1.0", "0.2.0", &files).is_err());
    assert!(e.store.list("launcher/").unwrap().is_empty());
}

#[test]
fn launcher_rejects_same_version_different_hash() {
    let e = env();
    let files = launcher_files(e._tmp.path(), 1);
    publish_launcher(&e.store, &key(), "k1", "0.1.0", "0.1.0", &files).unwrap();
    // Same bytes again is fine.
    publish_launcher(&e.store, &key(), "k1", "0.1.0", "0.1.0", &files).unwrap();
    let changed = launcher_files(e._tmp.path(), 9);
    let err = publish_launcher(&e.store, &key(), "k1", "0.1.0", "0.1.0", &changed).unwrap_err();
    assert!(format!("{err:#}").contains("different"), "{err:#}");
    let rel: LauncherRelease = load(&e.store, s3_keys::LATEST);
    let rf = &rel.files[&Platform::MacosArm64];
    assert_eq!(dist_format::sha256_hex(&e.store.get(&rf.key).unwrap().unwrap()), rf.sha256);
}

#[test]
fn gates_written_public() {
    let e = env();
    let g = GateAddr { api: "a:1".into(), game: "a:2".into(), cert_sha256: "ab".repeat(32) };
    publish_gates(&e.store, &key(), "k1", std::slice::from_ref(&g)).unwrap();
    assert!(e.root.join("public").join("gates.json").is_file());
    let gates: Gates = load(&e.store, s3_keys::GATES);
    assert_eq!(gates.format, 1);
    assert_eq!(gates.gates, vec![g]);
}

#[test]
fn keygen_refuses_overwrite() {
    let tmp = tempfile::tempdir().unwrap();
    let out = tmp.path().join("sub").join("owner.key");
    let public = keygen(&out).unwrap();
    let seed = std::fs::read(&out).unwrap();
    assert_eq!(seed.len(), 32);
    let sk = kubache_publish::config::load_signing_key(&out).unwrap();
    use base64::Engine;
    assert_eq!(
        public,
        base64::engine::general_purpose::STANDARD.encode(sk.verifying_key().to_bytes())
    );
    assert!(keygen(&out).is_err());
    assert_eq!(std::fs::read(&out).unwrap(), seed, "existing key untouched");
}

#[test]
fn config_debug_redacts_secret() {
    let cfg = kubache_publish::PublishConfig {
        signing_key: "k".into(),
        key_id: "k1".into(),
        keep_builds: None,
        s3: dist_format::S3Config {
            endpoint: "https://e".into(),
            region: "r".into(),
            bucket: "b".into(),
            access_key: "AK".into(),
            secret_key: "TOPSECRET".into(),
            path_style: true,
        },
    };
    assert!(!format!("{cfg:?}").contains("TOPSECRET"));
    assert!(!format!("{:?}", cfg.s3).contains("TOPSECRET"));
}

#[test]
fn flip_succeeds_with_only_released_manifests() {
    let e = env();
    build(&e, "b1");
    // No linux manifest exists anywhere in the store.
    assert!(!e.store.exists(&s3_keys::manifest("b1", Platform::LinuxX64)).unwrap());
    flip(&e.store, &key(), "k1", "alpha", "b1").unwrap();
    for &p in Platform::RELEASED {
        assert!(e.store.exists(&s3_keys::channel("alpha", p)).unwrap());
    }
    assert!(!e.store.exists(&s3_keys::channel("alpha", Platform::LinuxX64)).unwrap());
    prune(&e.store, &owner(), "alpha", "b1", 3, false).unwrap();
}

#[test]
fn build_refuses_unreleased_platform_tree() {
    let e = env();
    let dir = e._tmp.path().join("linux-x64");
    write(&dir, "bin/kubache", &noise(2 << 20, 1));
    write(&dir, "resources/a/one.txt", b"one");
    let mut trees = e.trees.clone();
    trees.push((Platform::LinuxX64, dir));
    let err = publish_build(&e.store, &key(), "k1", "b1", &trees, false).unwrap_err();
    assert!(format!("{err:#}").contains("linux-x64"), "{err:#}");
    assert!(e.store.list("").unwrap().is_empty(), "nothing uploaded");
}

#[test]
fn launcher_refuses_unreleased_platform_file() {
    let e = env();
    let mut files = launcher_files(e._tmp.path(), 1);
    let f = e._tmp.path().join("launcher-linux-x64");
    std::fs::write(&f, [1u8]).unwrap();
    files.push((Platform::LinuxX64, f));
    let err = publish_launcher(&e.store, &key(), "k1", "0.1.0", "0.1.0", &files).unwrap_err();
    assert!(format!("{err:#}").contains("linux-x64"), "{err:#}");
    assert!(e.store.list("launcher/").unwrap().is_empty());
}

// ---- owner rule 14.12.2026: keep the last K builds the channel pointed at ----

/// Publishes `id` with a launcher binary of its own (so it has a pack no other build shares) and
/// flips the channel to it.
fn build_and_flip(e: &Env, id: &str, seed: u8) {
    write(&e.trees[0].1, "bin/kubache.exe", &noise(2 << 20, seed));
    build(e, id);
    flip(&e.store, &key(), "k1", "alpha", id).unwrap();
}

fn has_build(e: &Env, id: &str) -> bool {
    Platform::RELEASED.iter().all(|&p| e.store.exists(&s3_keys::manifest(id, p)).unwrap())
}

fn history(e: &Env) -> Vec<String> {
    kubache_publish::read_history(&e.store, "alpha").unwrap().builds
}

#[test]
fn keep_3_keeps_the_last_three_flipped_builds() {
    let e = env();
    for (i, id) in ["b1", "b2", "b3", "b4"].iter().enumerate() {
        build_and_flip(&e, id, 10 + i as u8);
    }
    let packs: Vec<_> = ["b1", "b2", "b3", "b4"].iter().map(|id| pack_keys(&e, id)).collect();
    assert_eq!(history(&e), ["b4", "b3", "b2", "b1"]);

    let report = prune(&e.store, &owner(), "alpha", "b4", 3, false).unwrap();

    assert_eq!(report.kept_builds, ["b4", "b3", "b2"]);
    assert!(!has_build(&e, "b1"));
    for id in ["b2", "b3", "b4"] {
        assert!(has_build(&e, id), "{id} must stay");
    }
    let kept: BTreeSet<_> = packs[1..].iter().flatten().cloned().collect();
    for k in &kept {
        assert!(e.store.exists(k).unwrap(), "pack of a kept build must stay: {k}");
    }
    let only_b1: Vec<_> = packs[0].difference(&kept).collect();
    assert!(!only_b1.is_empty());
    for k in only_b1 {
        assert!(!e.store.exists(k).unwrap(), "b1's own pack must go: {k}");
    }
    assert_eq!(report.kept_packs, kept.len());
}

#[test]
fn rollback_is_a_flip_to_a_kept_build() {
    let e = env();
    for (i, id) in ["b1", "b2", "b3"].iter().enumerate() {
        build_and_flip(&e, id, 20 + i as u8);
    }
    prune(&e.store, &owner(), "alpha", "b3", 3, false).unwrap();
    let before = e.store.list("").unwrap();

    // Back to b1 without publishing anything: pointers name b1, nothing of the three goes.
    let report = flip_and_prune(&e.store, &key(), "k1", "alpha", "b1", Some(3), false).unwrap();
    for &p in Platform::RELEASED {
        let ptr: ChannelPointer = load(&e.store, &s3_keys::channel("alpha", p));
        assert_eq!(ptr.build, "b1");
    }
    assert!(report.deleted.is_empty(), "{:?}", report.deleted);
    assert_eq!(report.kept_builds, ["b1", "b3", "b2"]);
    assert_eq!(history(&e), ["b1", "b3", "b2"]);
    let after: BTreeSet<_> = e.store.list("").unwrap().into_iter().collect();
    for k in before.iter().filter(|k| k.starts_with("builds/") || k.starts_with("packs/")) {
        assert!(after.contains(k), "{k} must stay");
    }

    // A new build then pushes out the oldest of the history (b2), not the rolled-back b1.
    build_and_flip(&e, "b4", 30);
    let report = prune(&e.store, &owner(), "alpha", "b4", 3, false).unwrap();
    assert_eq!(report.kept_builds, ["b4", "b1", "b3"]);
    assert!(!has_build(&e, "b2"));
    assert!(has_build(&e, "b1") && has_build(&e, "b3"));
}

#[test]
fn a_build_never_flipped_to_is_pruned() {
    let e = env();
    build_and_flip(&e, "b1", 40);
    write(&e.trees[0].1, "bin/kubache.exe", &noise(2 << 20, 41));
    build(&e, "b2"); // published, not flipped
    let report = prune(&e.store, &owner(), "alpha", "b1", 3, false).unwrap();
    assert_eq!(report.kept_builds, ["b1"]);
    assert!(has_build(&e, "b1") && !has_build(&e, "b2"));
}

#[test]
fn without_a_history_only_the_live_build_is_known() {
    let e = env();
    build_and_flip(&e, "b1", 50);
    build_and_flip(&e, "b2", 51);
    // A store from before the history existed.
    e.store.delete(&kubache_publish::history_key("alpha")).unwrap();
    let report = prune(&e.store, &owner(), "alpha", "b2", 3, false).unwrap();
    assert_eq!(report.kept_builds, ["b2"]);
    assert!(!has_build(&e, "b1"));
    // The next flip starts the history again.
    build_and_flip(&e, "b3", 52);
    assert_eq!(history(&e), ["b3", "b2"]);
}

#[test]
fn the_first_flip_with_history_keeps_the_build_the_channel_pointed_at() {
    let e = env();
    build_and_flip(&e, "b1", 55);
    // A store published before the history existed: only the pointer names b1.
    e.store.delete(&kubache_publish::history_key("alpha")).unwrap();
    write(&e.trees[0].1, "bin/kubache.exe", &noise(2 << 20, 56));
    build(&e, "b2");
    let report = flip_and_prune(&e.store, &key(), "k1", "alpha", "b2", Some(3), false).unwrap();
    assert_eq!(report.kept_builds, ["b2", "b1"]);
    assert_eq!(history(&e), ["b2", "b1"]);
    assert!(has_build(&e, "b1"));
    flip_and_prune(&e.store, &key(), "k1", "alpha", "b1", Some(3), false).unwrap();
    assert_eq!(history(&e), ["b1", "b2"]);
}

#[test]
fn keep_0_is_refused_and_dry_run_writes_no_history() {
    let e = env();
    build_and_flip(&e, "b1", 60);
    let before = e.store.list("").unwrap();
    assert!(prune(&e.store, &owner(), "alpha", "b1", 0, false).is_err());
    assert_untouched(&e, &before);

    write(&e.trees[0].1, "bin/kubache.exe", &noise(2 << 20, 61));
    build(&e, "b2");
    let before = e.store.list("").unwrap();
    let report = flip_and_prune(&e.store, &key(), "k1", "alpha", "b2", Some(3), true).unwrap();
    assert_eq!(report.kept_builds, ["b2", "b1"]);
    assert!(report.deleted.is_empty());
    assert_untouched(&e, &before);
    assert_eq!(history(&e), ["b1"]);
}

#[test]
fn channel_state_names_the_live_build_and_the_history() {
    let e = env();
    let empty = channel_state(&e.store, &owner(), "alpha").unwrap();
    assert!(empty.live.iter().all(|(_, b)| b.is_none()), "{empty:?}");
    assert!(empty.history.is_empty());
    two_builds_flipped(&e);
    flip(&e.store, &key(), "k1", "alpha", "b1").unwrap();
    let s = channel_state(&e.store, &owner(), "alpha").unwrap();
    assert_eq!(s.live.len(), Platform::RELEASED.len());
    assert!(s.live.iter().all(|(_, b)| b.as_deref() == Some("b1")), "{s:?}");
    assert_eq!(s.history, ["b1", "b2"]);
    // A pointer signed by someone else does not count as live.
    let other = [OwnerKey { id: "k1".into(), key: SigningKey::from_bytes(&[9; 32]).verifying_key() }];
    let s = channel_state(&e.store, &other, "alpha").unwrap();
    assert!(s.live.iter().all(|(_, b)| b.is_none()), "{s:?}");
}

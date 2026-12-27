use dist_format::{Platform, tester_key};
use launcher::baked::Baked;
use launcher::installed::{self, Installed, InstalledFile};
use launcher::{DataDirs, keyfile};
use std::collections::BTreeMap;

fn dirs() -> (tempfile::TempDir, DataDirs) {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("Пользователь Тест").join("Kubache");
    let d = DataDirs::at(&root);
    (t, d)
}

fn sample(build: &str) -> Installed {
    let mut files = BTreeMap::new();
    files.insert(
        "bin/kubache.exe".to_string(),
        InstalledFile { size: 12, sha256: "ab".repeat(32), pending: false },
    );
    Installed { format: 1, build: build.into(), platform: Platform::WindowsX64, files }
}

#[test]
fn key_roundtrip_normalized() {
    let (_t, d) = dirs();
    assert_eq!(keyfile::load(&d).unwrap(), None);
    let key = tester_key::generate();
    let messy = format!("  {}  ", key.to_lowercase());
    keyfile::save(&d, &messy).unwrap();
    assert_eq!(keyfile::load(&d).unwrap(), Some(key.clone()));
    assert_eq!(std::fs::read_to_string(&d.key_file).unwrap(), key);
    keyfile::clear(&d).unwrap();
    assert_eq!(keyfile::load(&d).unwrap(), None);
    keyfile::clear(&d).unwrap();
}

#[test]
fn corrupt_key_is_none_and_kept() {
    let (_t, d) = dirs();
    std::fs::create_dir_all(&d.root).unwrap();
    std::fs::write(&d.key_file, "garbage").unwrap();
    assert_eq!(keyfile::load(&d).unwrap(), None);
    assert!(d.key_file.exists());
    assert!(keyfile::save(&d, "not a key").is_err());
    // save overwrites the corrupt file
    let key = tester_key::generate();
    keyfile::save(&d, &key).unwrap();
    assert_eq!(keyfile::load(&d).unwrap(), Some(key));
}

#[test]
fn installed_roundtrip() {
    let (_t, d) = dirs();
    assert_eq!(installed::load(&d).unwrap(), None);
    let i = sample("b1");
    installed::store(&d, &i).unwrap();
    assert_eq!(installed::load(&d).unwrap(), Some(i));
    let j = sample("b2");
    installed::store(&d, &j).unwrap();
    assert_eq!(installed::load(&d).unwrap(), Some(j));
}

#[test]
fn installed_unknown_format_is_error() {
    let (_t, d) = dirs();
    std::fs::create_dir_all(&d.root).unwrap();
    let mut i = sample("b1");
    i.format = 2;
    std::fs::write(&d.installed_file, serde_json::to_vec(&i).unwrap()).unwrap();
    assert!(installed::load(&d).is_err());
}

#[test]
fn installed_store_is_atomic() {
    let (_t, d) = dirs();
    let old = sample("old");
    installed::store(&d, &old).unwrap();

    // Injected fault: the temp write fails halfway.
    let r = installed::store_with(&d, &sample("new"), |tmp, bytes| {
        std::fs::write(tmp, &bytes[..bytes.len() / 2])?;
        Err(std::io::Error::other("disk full"))
    });
    assert!(r.is_err());
    assert_eq!(installed::load(&d).unwrap(), Some(old.clone()));
    assert!(!d.root.join(installed::tmp_name()).exists());

    // Real fault: a directory sits at the temp path.
    std::fs::create_dir(d.root.join(installed::tmp_name())).unwrap();
    assert!(installed::store(&d, &sample("new")).is_err());
    assert_eq!(installed::load(&d).unwrap(), Some(old));
}

#[test]
fn baked_parses() {
    // The file shipped in the repo parses (an invalid one would silently degrade to empty).
    let _ = Baked::load();
    let shipped = Baked::parse(include_str!("../baked.toml")).expect("the shipped baked.toml parses");
    let b = Baked::from_sources(include_str!("../baked.toml"), None);
    assert_eq!(b.owner_keys.len(), shipped.owner_keys.len());
    assert_eq!(b.gates_url, shipped.gates_url);

    let b = Baked::parse(
        "gates_url = \"https://example.test/g\"\ngates = [{ api = \"a:1\", game = \"g:2\", cert_sha256 = \"ff\" }]",
    )
    .unwrap();
    assert_eq!(b.gates.len(), 1);
    assert_eq!(b.gates_url, "https://example.test/g");
    // Broken toml degrades to empty.
    assert!(Baked::from_sources("= = =", None).gates.is_empty());
}

#[test]
#[cfg(any(debug_assertions, feature = "dev-override"))]
fn override_env_used() {
    let json = r#"{"api":"x:1","game":"y:2","cert_sha256":"aa"}"#;
    let b = Baked::from_sources(include_str!("../baked.toml"), Some(json));
    assert_eq!(b.gates.len(), 1);
    assert_eq!(b.gates[0].game, "y:2");
    // Invalid JSON is ignored.
    let b = Baked::from_sources(
        "gates = [{ api = \"a:1\", game = \"g:2\", cert_sha256 = \"ff\" }]",
        Some("{nope"),
    );
    assert_eq!(b.gates[0].api, "a:1");
}

#[test]
fn dirs_layout() {
    let (_t, d) = dirs();
    assert!(d.game_home().starts_with(&d.game));
    assert!(d.game_resources().ends_with("resources"));
    assert!(d.game_bin().ends_with("bin"));
}

#[test]
fn installed_rejects_unsafe_paths() {
    let (_t, d) = dirs();
    for bad in ["../x", "/abs", "C:/x", "a\\b", "", "a/./b", "a/../b", "CON", "a\u{0}b"] {
        let mut i = sample("b");
        i.files.insert(
            bad.to_string(),
            InstalledFile { size: 1, sha256: "ab".repeat(32), pending: false },
        );
        installed::store(&d, &i).unwrap();
        assert!(installed::load(&d).is_err(), "accepted {bad:?}");
    }
    for bad_sha in ["abc", &"AB".repeat(32), &"zz".repeat(32)] {
        let mut i = sample("b");
        i.files.insert(
            "ok.txt".into(),
            InstalledFile { size: 1, sha256: bad_sha.to_string(), pending: false },
        );
        installed::store(&d, &i).unwrap();
        assert!(installed::load(&d).is_err(), "accepted sha {bad_sha:?}");
    }
}

#[test]
fn store_rejects_bad_format_and_tmp_is_per_process() {
    let (_t, d) = dirs();
    let mut i = sample("b");
    i.format = 2;
    assert!(installed::store(&d, &i).is_err());
    assert!(!d.installed_file.exists());
    assert!(installed::tmp_name().contains(&std::process::id().to_string()));
}

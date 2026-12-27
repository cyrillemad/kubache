use base64::{Engine, engine::general_purpose::STANDARD};
use dist_format::*;
use ed25519_dalek::{Signer, SigningKey};
use std::collections::BTreeMap;

fn keypair() -> (SigningKey, Vec<OwnerKey>) {
    let sk = SigningKey::from_bytes(&[7u8; 32]);
    let b64 = STANDARD.encode(sk.verifying_key().to_bytes());
    let ok = OwnerKey::from_base64("owner-1", &b64).unwrap();
    (sk, vec![ok])
}

fn pointer() -> ChannelPointer {
    ChannelPointer {
        format: 1,
        channel: "alpha".into(),
        platform: Platform::WindowsX64,
        build: "2026-12-14.2".into(),
    }
}

#[test]
fn sign_verify_roundtrip() {
    let (sk, keys) = keypair();
    let s = sign(&pointer(), &sk, "owner-1");
    let back: ChannelPointer = s.verify(&keys).unwrap();
    assert_eq!(back, pointer());
}

#[test]
fn tampered_payload_rejected() {
    let (sk, keys) = keypair();
    let mut s = sign(&pointer(), &sk, "owner-1");
    // Still valid base64 and valid JSON, but not what was signed.
    let mut other = pointer();
    other.build = "2026-12-14.3".into();
    s.payload = STANDARD.encode(serde_json::to_vec(&other).unwrap());
    assert!(matches!(
        s.verify::<ChannelPointer>(&keys),
        Err(FormatError::BadSignature)
    ));
}

#[test]
fn unknown_key_id_rejected() {
    let (sk, keys) = keypair();
    let s = sign(&pointer(), &sk, "owner-2");
    assert!(matches!(
        s.verify::<ChannelPointer>(&keys),
        Err(FormatError::UnknownKeyId(_))
    ));
}

#[test]
fn wrong_key_rejected() {
    let (_, keys) = keypair();
    let other = SigningKey::from_bytes(&[9u8; 32]);
    let s = sign(&pointer(), &other, "owner-1");
    assert!(matches!(
        s.verify::<ChannelPointer>(&keys),
        Err(FormatError::BadSignature)
    ));
}

#[test]
fn mangled_signature_rejected() {
    let (sk, keys) = keypair();
    let mut s = sign(&pointer(), &sk, "owner-1");
    let mut sig = STANDARD.decode(&s.signature).unwrap();
    sig[0] ^= 0xff;
    s.signature = STANDARD.encode(&sig);
    assert!(matches!(
        s.verify::<ChannelPointer>(&keys),
        Err(FormatError::BadSignature)
    ));
    s.signature = STANDARD.encode(&sig[..10]);
    assert!(matches!(
        s.verify::<ChannelPointer>(&keys),
        Err(FormatError::BadSignature)
    ));
}

#[test]
fn malformed_base64_rejected() {
    let (sk, keys) = keypair();
    let mut s = sign(&pointer(), &sk, "owner-1");
    s.payload = "!!!not base64!!!".into();
    assert!(matches!(
        s.verify::<ChannelPointer>(&keys),
        Err(FormatError::Base64(_))
    ));
    let mut s = sign(&pointer(), &sk, "owner-1");
    s.signature = "%%%".into();
    assert!(matches!(
        s.verify::<ChannelPointer>(&keys),
        Err(FormatError::Base64(_))
    ));
}

#[test]
fn valid_signature_over_non_json_rejected() {
    let (sk, keys) = keypair();
    let bytes = b"this is not json";
    let s = Signed {
        payload: STANDARD.encode(bytes),
        signature: STANDARD.encode(sk.sign(bytes).to_bytes()),
        key_id: "owner-1".into(),
    };
    assert!(matches!(
        s.verify::<ChannelPointer>(&keys),
        Err(FormatError::Json(_))
    ));
}

#[test]
fn owner_key_wrong_length_rejected() {
    assert!(OwnerKey::from_base64("k", &STANDARD.encode([1u8; 31])).is_err());
    assert!(OwnerKey::from_base64("k", &STANDARD.encode([1u8; 33])).is_err());
    assert!(OwnerKey::from_base64("k", "###").is_err());
}

#[test]
fn platform_strings() {
    assert_eq!(serde_json::to_string(&Platform::MacosArm64).unwrap(), "\"macos-arm64\"");
    assert_eq!(serde_json::to_string(&Platform::WindowsX64).unwrap(), "\"windows-x64\"");
    assert_eq!(serde_json::to_string(&Platform::LinuxX64).unwrap(), "\"linux-x64\"");
    for p in Platform::ALL {
        assert_eq!(serde_json::to_string(&p).unwrap(), format!("\"{}\"", p.as_str()));
    }
    assert!(Platform::ALL.contains(&Platform::current()));
}

#[test]
fn released_platforms_are_win_and_mac() {
    assert_eq!(Platform::RELEASED, &[Platform::WindowsX64, Platform::MacosArm64]);
    assert!(Platform::RELEASED.iter().all(|p| Platform::ALL.contains(p)));
    assert!(!Platform::RELEASED.contains(&Platform::LinuxX64));
}

fn h(c: char) -> String {
    c.to_string().repeat(64)
}

fn entry(path: &str) -> FileEntry {
    FileEntry {
        path: path.into(),
        size: 1,
        sha256: h('a'),
        exec: false,
        pack: h('b'),
    }
}

fn manifest_with(paths: &[&str], launch: &str) -> Manifest {
    Manifest {
        format: 1,
        build: "b".into(),
        platform: Platform::LinuxX64,
        launch: launch.into(),
        files: paths.iter().map(|p| entry(p)).collect(),
        packs: vec![PackEntry { id: h('b'), size: 1 }],
    }
}

#[test]
fn manifest_accepts_good() {
    manifest_with(&["bin/game", "res/a.txt", "res/console.txt"], "bin/game")
        .validate()
        .unwrap();
}

#[test]
fn manifest_rejects_unsafe_paths() {
    for bad in ["../x", "/abs", "a\\b", "a//b", "", "C:/x", "a/../b", "a/./b"] {
        let m = manifest_with(&[bad], bad);
        assert!(m.validate().is_err(), "should reject {bad:?}");
    }
}

#[test]
fn manifest_rejects_trailing_dot_or_space() {
    for bad in ["a./b", "a/b.", "a/b ", "a /b"] {
        let m = manifest_with(&[bad], bad);
        assert!(matches!(m.validate(), Err(FormatError::UnsafePath(_))), "{bad:?}");
    }
}

#[test]
fn manifest_rejects_windows_reserved_names() {
    for bad in ["nul", "bin/CON", "aux.txt", "a/Prn.tar.gz", "com1", "lpt9.log", "x/COM5.dat"] {
        let m = manifest_with(&[bad], bad);
        assert!(matches!(m.validate(), Err(FormatError::UnsafePath(_))), "{bad:?}");
    }
}

#[test]
fn manifest_rejects_control_characters() {
    for bad in ["a\0b", "a\u{1}b", "a\nb", "a\tb"] {
        let m = manifest_with(&[bad], bad);
        assert!(matches!(m.validate(), Err(FormatError::UnsafePath(_))), "{bad:?}");
    }
}

#[test]
fn manifest_rejects_file_that_is_dir_prefix() {
    let m = manifest_with(&["a", "a/b"], "a");
    assert!(matches!(m.validate(), Err(FormatError::DuplicatePath(_))));
    let m = manifest_with(&["a/b", "A"], "A");
    assert!(m.validate().is_err());
}

#[test]
fn manifest_rejects_bad_hashes() {
    for bad in ["", "ab", &"A".repeat(64), &"g".repeat(64), &"a".repeat(63), &"a".repeat(65)] {
        let mut m = manifest_with(&["bin/game"], "bin/game");
        m.files[0].sha256 = bad.to_string();
        assert!(m.validate().is_err(), "sha {bad:?}");
        let mut m = manifest_with(&["bin/game"], "bin/game");
        m.packs[0].id = bad.to_string();
        m.files[0].pack = bad.to_string();
        assert!(m.validate().is_err(), "pack id {bad:?}");
    }
}

#[test]
fn manifest_rejects_duplicate_pack_ids() {
    let mut m = manifest_with(&["bin/game"], "bin/game");
    m.packs.push(PackEntry { id: h('b'), size: 2 });
    assert!(matches!(m.validate(), Err(FormatError::DuplicatePack(_))));
}

#[test]
fn manifest_rejects_case_duplicates() {
    let m = manifest_with(&["bin/A", "bin/a"], "bin/A");
    assert!(matches!(m.validate(), Err(FormatError::DuplicatePath(_))));
}

#[test]
fn manifest_rejects_dangling_pack_and_launch() {
    let mut m = manifest_with(&["bin/game"], "bin/game");
    m.files[0].pack = h('c');
    assert!(matches!(m.validate(), Err(FormatError::DanglingPack { .. })));
    let m = manifest_with(&["bin/game"], "bin/other");
    assert!(matches!(m.validate(), Err(FormatError::DanglingLaunch(_))));
}

#[test]
fn tester_key_format() {
    let k = tester_key::generate();
    let body = k.strip_prefix("kb1-").expect("prefix");
    assert_eq!(body.len(), 26);
    assert!(body.chars().all(|c| c.is_ascii_uppercase() || ('2'..='7').contains(&c)));
    assert_eq!(tester_key::normalize(&k).unwrap(), k);
}

#[test]
fn tester_key_normalize() {
    let n = tester_key::normalize(" kb1-abcd efgh-ijkl-mnop-qrst-uvwx-yz ").unwrap();
    assert_eq!(n, "kb1-ABCDEFGHIJKLMNOPQRSTUVWXYZ");
    // Pasted from a terminal or chat: line breaks and tabs around and inside.
    let pasted = tester_key::normalize("\r\n\tkb1-ABCD-EFGH-IJKL-MNOP-QRST-UVWX-YZ\r\n").unwrap();
    assert_eq!(pasted, "kb1-ABCDEFGHIJKLMNOPQRSTUVWXYZ");
    assert!(tester_key::normalize("kb2-ABCDEFGHIJKLMNOPQRSTUVWXYZ").is_err());
    assert!(tester_key::normalize("kb1-ABCDEFGHIJKLMNOPQRSTUVWXY").is_err());
    assert!(tester_key::normalize("kb1-ABCDEFGHIJKLMNOPQRSTUVWX10").is_err());
}

#[test]
fn tester_key_hash_stable() {
    let a = tester_key::hash("kb1-AAAAAAAAAAAAAAAAAAAAAAAAAA");
    assert_eq!(a, tester_key::hash("kb1-AAAAAAAAAAAAAAAAAAAAAAAAAA"));
    assert_ne!(a, tester_key::hash("kb1-BBBBBBBBBBBBBBBBBBBBBBBBBB"));
}

#[test]
fn s3_keys_and_sha() {
    assert_eq!(s3_keys::pack("ab"), "packs/ab.tar.zst");
    assert_eq!(s3_keys::manifest("b1", Platform::LinuxX64), "builds/b1/linux-x64.json");
    assert_eq!(s3_keys::channel("alpha", Platform::MacosArm64), "channels/alpha/macos-arm64.json");
    assert_eq!(
        s3_keys::launcher_file(Platform::WindowsX64, "1.0.0", "k.exe"),
        "launcher/windows-x64/1.0.0/k.exe"
    );
    assert_eq!(
        sha256_hex(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
}

#[test]
fn sha256_file_streams() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("abc.bin");
    std::fs::write(&p, b"abc").unwrap();
    let (hash, n) = sha256_file(&p).unwrap();
    assert_eq!(n, 3);
    assert_eq!(hash, sha256_hex(b"abc"));
}

#[test]
fn launcher_release_roundtrip() {
    let mut files = BTreeMap::new();
    files.insert(
        Platform::WindowsX64,
        ReleaseFile { key: "launcher/windows-x64/1.0.0/k.exe".into(), sha256: h('a'), size: 10 },
    );
    files.insert(
        Platform::MacosArm64,
        ReleaseFile { key: "launcher/macos-arm64/1.0.0/k".into(), sha256: h('b'), size: 20 },
    );
    let r = LauncherRelease { format: 1, latest: "1.0.0".into(), min: "0.9.0".into(), files };
    let json = serde_json::to_string(&r).unwrap();
    assert!(json.contains("\"windows-x64\":{"), "{json}");
    assert!(json.contains("\"macos-arm64\":{"), "{json}");
    let back: LauncherRelease = serde_json::from_str(&json).unwrap();
    assert_eq!(back, r);
}

#[test]
fn gates_roundtrip() {
    let g = Gates {
        format: 1,
        gates: vec![GateAddr {
            api: "gate.example.org:8443".into(),
            game: "gate.example.org:25565".into(),
            cert_sha256: h('c'),
        }],
    };
    let back: Gates = serde_json::from_str(&serde_json::to_string(&g).unwrap()).unwrap();
    assert_eq!(back, g);
}

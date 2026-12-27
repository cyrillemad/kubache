use dist_format::tester_key;
use kubache_gate::keys::KeyStore;

fn store() -> (tempfile::TempDir, std::path::PathBuf, KeyStore) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("keys.sqlite");
    let s = KeyStore::open(&path).unwrap();
    (dir, path, s)
}

#[test]
fn add_then_lookup() {
    let (_d, _p, s) = store();
    let key = s.add("Cyrille").unwrap();
    assert!(key.starts_with("kb1-"));
    let h = tester_key::hash(&tester_key::normalize(&key).unwrap());
    let row = s.lookup(&h).unwrap().unwrap();
    assert_eq!(row.nick, "Cyrille");
    assert!(row.revoked.is_none());
    assert!(row.last_seen.is_none());
    s.touch("Cyrille", 1234).unwrap();
    assert_eq!(s.lookup(&h).unwrap().unwrap().last_seen, Some(1234));
    assert!(s.lookup(&[0u8; 32]).unwrap().is_none());
    assert_eq!(s.list().unwrap().len(), 1);
}

#[test]
fn duplicate_nick_case_insensitive_rejected() {
    let (_d, _p, s) = store();
    s.add("Cyrille").unwrap();
    assert!(s.add("cyrille").is_err());
}

#[test]
fn invalid_nick_rejected() {
    let (_d, _p, s) = store();
    assert!(s.add("ab").is_err());
    assert!(s.add("имя").is_err());
    assert!(s.add(&"a".repeat(17)).is_err());
    assert!(s.add("bad nick").is_err());
    assert!(s.list().unwrap().is_empty());
    assert!(s.add(&"a".repeat(16)).is_ok());
}

#[test]
fn revoke_marks_row() {
    let (_d, _p, s) = store();
    let key = s.add("Cyrille").unwrap();
    s.revoke("cyrille").unwrap();
    let h = tester_key::hash(&tester_key::normalize(&key).unwrap());
    let row = s.lookup(&h).unwrap().unwrap();
    assert!(row.revoked.is_some());
    assert_eq!(s.revoked_since(0).unwrap(), vec!["Cyrille".to_string()]);
    assert!(s.revoked_since(i64::MAX).unwrap().is_empty());
    assert!(s.revoke("nobody").is_err());
}

#[test]
fn plaintext_key_not_stored() {
    let (_d, p, s) = store();
    let key = s.add("Cyrille").unwrap();
    drop(s);
    let bytes = std::fs::read(&p).unwrap();
    let body = key.strip_prefix("kb1-").unwrap();
    assert!(!bytes.windows(key.len()).any(|w| w == key.as_bytes()));
    assert!(!bytes.windows(body.len()).any(|w| w == body.as_bytes()));
}

#[test]
fn by_nick_is_case_insensitive_and_shows_revoked() {
    let (_d, _p, s) = store();
    s.add("Steve_1").unwrap();
    assert_eq!(s.by_nick("steve_1").unwrap().unwrap().nick, "Steve_1");
    assert!(s.by_nick("nobody").unwrap().is_none());
    s.revoke("Steve_1").unwrap();
    assert!(s.by_nick("STEVE_1").unwrap().unwrap().revoked.is_some());
}

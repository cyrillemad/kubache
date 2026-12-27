//! Real-bucket smoke test. Ignored by default; run with
//! `KUBACHE_S3_TEST_CONFIG=<publish.toml> cargo test -p kubache-publish s3_roundtrip_smoke -- --ignored --nocapture`.
//! Writes only under `smoke-test/<random>/` and cleans up even on failure.

use kubache_publish::{ObjectStore, PublishConfig, S3Store};

struct Cleanup<'a> {
    store: &'a S3Store,
    prefix: String,
}

impl Drop for Cleanup<'_> {
    fn drop(&mut self) {
        if let Ok(keys) = self.store.list(&self.prefix) {
            for k in keys {
                assert!(k.starts_with("smoke-test/"));
                let _ = self.store.delete(&k);
            }
        }
    }
}

#[test]
#[ignore]
fn s3_roundtrip_smoke() {
    let path = std::env::var("KUBACHE_S3_TEST_CONFIG")
        .expect("set KUBACHE_S3_TEST_CONFIG to a publish.toml");
    let cfg = PublishConfig::load(std::path::Path::new(&path)).unwrap();
    let store = S3Store::new(&cfg.s3).unwrap();

    let mut rnd = [0u8; 8];
    rand_fill(&mut rnd);
    let prefix = format!("smoke-test/{}/", rnd.iter().map(|b| format!("{b:02x}")).collect::<String>());
    let _cleanup = Cleanup { store: &store, prefix: prefix.clone() };

    let key = format!("{prefix}a.txt");
    let public_key = format!("{prefix}pub.txt");
    assert!(!store.exists(&key).unwrap(), "fresh key must not exist");
    store.put(&key, b"hello", false).unwrap();
    assert!(store.exists(&key).unwrap());
    assert_eq!(store.get(&key).unwrap().as_deref(), Some(&b"hello"[..]));
    assert_eq!(store.get(&format!("{prefix}missing")).unwrap(), None);
    assert_eq!(store.list(&prefix).unwrap(), vec![key.clone()]);

    // Informational: does the provider honor x-amz-acl: public-read?
    match store.put(&public_key, b"public", true) {
        Err(e) => println!("PUBLIC-READ: put with x-amz-acl failed: {e:#}"),
        Ok(()) => {
            let url = store.public_url(&public_key).unwrap();
            let anon = reqwest::blocking::Client::new().get(&url).send();
            match anon {
                Ok(r) => {
                    let st = r.status();
                    let body = r.text().unwrap_or_default();
                    println!(
                        "PUBLIC-READ: anonymous GET status {st}; body matches: {}",
                        body == "public"
                    );
                }
                Err(e) => println!("PUBLIC-READ: anonymous GET failed: {e}"),
            }
            // And the private object must NOT be anonymously readable.
            let url = store.public_url(&key).unwrap();
            if let Ok(r) = reqwest::blocking::Client::new().get(&url).send() {
                println!("PRIVATE object anonymous GET status {}", r.status());
            }
        }
    }

    for k in store.list(&prefix).unwrap() {
        store.delete(&k).unwrap();
    }
    assert!(!store.exists(&key).unwrap());
    assert!(store.list(&prefix).unwrap().is_empty());
}

fn rand_fill(buf: &mut [u8]) {
    use rand::RngCore;
    rand::rngs::OsRng.fill_bytes(buf);
}

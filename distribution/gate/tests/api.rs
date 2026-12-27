use std::net::SocketAddr;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::connect_info::MockConnectInfo;
use axum::http::{Request, StatusCode};
use dist_format::api::{SessionResponse, TicketResponse};
use dist_format::report_token::{self, TokenSigner};
use dist_format::{
    ChannelPointer, FileEntry, LauncherRelease, Manifest, OwnerKey, PackEntry, Platform,
    ReleaseFile, Signed, s3_keys, sha256_hex, sign,
};
use ed25519_dalek::SigningKey;
use http_body_util::BodyExt;
use kubache_gate::api::{ApiState, router};
use kubache_gate::keys::KeyStore;
use kubache_gate::ratelimit::RateLimiter;
use kubache_gate::source::{ChannelSource, MemReader, ObjectReader};
use kubache_gate::ticket::TicketSigner;
use serde_json::{Value, json};
use tempfile::TempDir;

const NOW: i64 = 1_800_000_000;
const CHANNEL: &str = "alpha";

struct Env {
    router: Router,
    mem: Arc<MemReader>,
    clock: Arc<AtomicI64>,
    owner: SigningKey,
    db: std::path::PathBuf,
    key: String,
    _dir: TempDir,
}

fn owner() -> SigningKey {
    SigningKey::from_bytes(&[1u8; 32])
}

fn manifest(build: &str, platform: Platform, pack_seeds: &[&str]) -> Manifest {
    let packs: Vec<PackEntry> = pack_seeds
        .iter()
        .map(|s| PackEntry { id: sha256_hex(s.as_bytes()), size: 10 })
        .collect();
    Manifest {
        format: 1,
        build: build.into(),
        platform,
        launch: "bin/game".into(),
        files: vec![FileEntry {
            path: "bin/game".into(),
            size: 1,
            sha256: sha256_hex(b"g"),
            exec: true,
            pack: packs[0].id.clone(),
        }],
        packs,
    }
}

fn put_build(mem: &MemReader, sk: &SigningKey, build: &str, platform: Platform, seeds: &[&str]) {
    let m = manifest(build, platform, seeds);
    mem.put(&s3_keys::manifest(build, platform), serde_json::to_vec(&sign(&m, sk, "o1")).unwrap());
    set_pointer(mem, sk, build, platform);
}

fn set_pointer(mem: &MemReader, sk: &SigningKey, build: &str, platform: Platform) {
    let p = ChannelPointer {
        format: 1,
        channel: CHANNEL.into(),
        platform,
        build: build.into(),
    };
    mem.put(&s3_keys::channel(CHANNEL, platform), serde_json::to_vec(&sign(&p, sk, "o1")).unwrap());
}

fn put_launcher(mem: &MemReader, sk: &SigningKey, platforms: &[Platform]) {
    let rel = LauncherRelease {
        format: 1,
        latest: "0.2.0".into(),
        min: "0.1.0".into(),
        files: platforms
            .iter()
            .map(|p| {
                (*p, ReleaseFile {
                    key: s3_keys::launcher_file(*p, "0.2.0", "launcher"),
                    sha256: sha256_hex(b"l"),
                    size: 5,
                })
            })
            .collect(),
    };
    mem.put(s3_keys::LATEST, serde_json::to_vec(&sign(&rel, sk, "o1")).unwrap());
}

fn env() -> Env {
    let dir = TempDir::new().unwrap();
    let db = dir.path().join("keys.sqlite");
    let store = KeyStore::open(&db).unwrap();
    let key = store.add("Steve_1").unwrap();
    let mem = Arc::new(MemReader::new());
    let sk = owner();
    let clock = Arc::new(AtomicI64::new(NOW));
    let c = clock.clone();
    let clock_fn: kubache_gate::source::Clock = Arc::new(move || c.load(Ordering::SeqCst));
    let owner_keys = vec![OwnerKey { id: "o1".into(), key: sk.verifying_key() }];
    let state = ApiState {
        keys: Arc::new(Mutex::new(store)),
        source: Arc::new(ChannelSource::new(mem.clone(), CHANNEL.into(), owner_keys, clock_fn.clone())),
        signer: TicketSigner::new([9u8; 32]),
        report_signer: TokenSigner::new([5u8; 32]),
        limiter: RateLimiter::new(),
        clock: clock_fn,
        presign_ttl: Duration::from_secs(3600),
    };
    let router = router(Arc::new(state))
        .layer(MockConnectInfo(SocketAddr::from(([203, 0, 113, 7], 5555))));
    Env { router, mem, clock, owner: sk, db, key, _dir: dir }
}

async fn post(router: &Router, path: &str, body: Value) -> (StatusCode, Value) {
    let (status, bytes) = post_raw(router, path, body).await;
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

async fn post_raw(router: &Router, path: &str, body: Value) -> (StatusCode, Vec<u8>) {
    use tower::ServiceExt;
    let req = Request::post(path)
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    let resp = router.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    (status, resp.into_body().collect().await.unwrap().to_bytes().to_vec())
}

fn session_body(key: &str, platform: &str) -> Value {
    json!({"key": key, "launcher_version": "0.1.0", "platform": platform, "installed_build": null})
}

fn ticket_body(key: &str, build: &str) -> Value {
    json!({"key": key, "platform": "windows-x64", "installed_build": build})
}

#[tokio::test]
async fn session_ok() {
    let e = env();
    put_build(&e.mem, &e.owner, "b1", Platform::WindowsX64, &["a", "b"]);
    put_launcher(&e.mem, &e.owner, &[Platform::WindowsX64, Platform::MacosArm64]);
    let (st, body) = post(&e.router, "/v1/session", session_body(&e.key, "windows-x64")).await;
    assert_eq!(st, StatusCode::OK, "{body}");
    let r: SessionResponse = serde_json::from_value(body).unwrap();
    assert_eq!(r.nick, "Steve_1");
    assert_eq!(r.build, "b1");
    assert_eq!(r.packs.len(), 2);
    for seed in ["a", "b"] {
        let id = sha256_hex(seed.as_bytes());
        assert_eq!(r.packs[&id], format!("mem://packs/{id}.tar.zst?ttl=3600"));
    }
    let keys = vec![OwnerKey { id: "o1".into(), key: e.owner.verifying_key() }];
    // The manifest comes as a link to the signed object in the bucket, with its size and hash.
    let key = s3_keys::manifest("b1", Platform::WindowsX64);
    assert_eq!(r.manifest.url, format!("mem://{key}?ttl=3600"));
    let object = e.mem.get(&key).await.unwrap().unwrap();
    assert_eq!(r.manifest.size, object.len() as u64);
    assert_eq!(r.manifest.sha256, sha256_hex(&object));
    let m: Manifest = serde_json::from_slice::<Signed>(&object).unwrap().verify(&keys).unwrap();
    assert_eq!(m.build, "b1");
    let l = r.launcher.expect("launcher block");
    assert_eq!(l.url, "mem://launcher/windows-x64/0.2.0/launcher?ttl=3600");
    let rel: LauncherRelease = l.release.verify(&keys).unwrap();
    assert_eq!(rel.latest, "0.2.0");
    // The bug report token names the key's nick, whatever the client says.
    let gate_key = TokenSigner::new([5u8; 32]).public_base64().parse().unwrap();
    let token = r.report_token.expect("report token");
    let claims = report_token::verify(&token.0, &[gate_key], 0).unwrap();
    assert_eq!((claims.nick.as_str(), claims.build.as_str()), ("Steve_1", "b1"));
    // last_seen was recorded
    let row = &KeyStore::open(&e.db).unwrap().list().unwrap()[0];
    assert_eq!(row.last_seen, Some(NOW));
}

/// A build with tens of thousands of files: the answer does not grow with the file count and
/// carries no inline manifest.
#[tokio::test]
async fn session_response_is_small_without_inline_manifest() {
    let e = env();
    let mut m = manifest("b1", Platform::WindowsX64, &["a", "b"]);
    let pack = m.packs[0].id.clone();
    m.files = (0..20_000)
        .map(|i| FileEntry {
            path: format!("home/data/f{i:05}.bin"),
            size: 1,
            sha256: sha256_hex(format!("{i}").as_bytes()),
            exec: false,
            pack: pack.clone(),
        })
        .collect();
    m.launch = "home/data/f00000.bin".into();
    let object = serde_json::to_vec(&sign(&m, &e.owner, "o1")).unwrap();
    assert!(object.len() > 2_000_000, "the fixture manifest is big: {}", object.len());
    e.mem.put(&s3_keys::manifest("b1", Platform::WindowsX64), object.clone());
    set_pointer(&e.mem, &e.owner, "b1", Platform::WindowsX64);
    put_launcher(&e.mem, &e.owner, &[Platform::WindowsX64]);

    let (st, raw) = post_raw(&e.router, "/v1/session", session_body(&e.key, "windows-x64")).await;
    assert_eq!(st, StatusCode::OK);
    assert!(raw.len() < 4096, "session answer is {} bytes", raw.len());
    let body: Value = serde_json::from_slice(&raw).unwrap();
    let link = body["manifest"].as_object().expect("manifest link object");
    let mut fields: Vec<&str> = link.keys().map(String::as_str).collect();
    fields.sort();
    assert_eq!(fields, ["sha256", "size", "url"], "only a link, no signed payload");
    assert_eq!(body["manifest"]["size"], object.len() as u64);
}

/// A manifest over the launcher's download limit would fail every tester: the gate reports no
/// build (and logs why) instead of announcing it.
#[tokio::test]
async fn oversize_manifest_is_no_build() {
    let e = env();
    let m = manifest("b1", Platform::WindowsX64, &["a"]);
    let mut signed = serde_json::to_vec(&sign(&m, &e.owner, "o1")).unwrap();
    // Still a valid signed document: JSON allows trailing whitespace.
    signed.resize(dist_format::api::MANIFEST_LIMIT as usize + 1, b' ');
    e.mem.put(&s3_keys::manifest("b1", Platform::WindowsX64), signed);
    set_pointer(&e.mem, &e.owner, "b1", Platform::WindowsX64);
    let (st, body) = post(&e.router, "/v1/session", session_body(&e.key, "windows-x64")).await;
    assert_eq!(st, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["error"], "no_build");
}

#[tokio::test]
async fn session_without_launcher_release_or_file_gives_null() {
    let e = env();
    put_build(&e.mem, &e.owner, "b1", Platform::WindowsX64, &["a"]);
    let (st, body) = post(&e.router, "/v1/session", session_body(&e.key, "windows-x64")).await;
    assert_eq!(st, StatusCode::OK);
    assert!(body["launcher"].is_null());

    // release exists but has no file for this platform; wait out the cache
    put_launcher(&e.mem, &e.owner, &[Platform::MacosArm64]);
    e.clock.fetch_add(31, Ordering::SeqCst);
    let (st, body) = post(&e.router, "/v1/session", session_body(&e.key, "windows-x64")).await;
    assert_eq!(st, StatusCode::OK);
    assert!(body["launcher"].is_null());
}

#[tokio::test]
async fn session_bad_launcher_signature_gives_null() {
    let e = env();
    put_build(&e.mem, &e.owner, "b1", Platform::WindowsX64, &["a"]);
    put_launcher(&e.mem, &SigningKey::from_bytes(&[2u8; 32]), &[Platform::WindowsX64]);
    let (st, body) = post(&e.router, "/v1/session", session_body(&e.key, "windows-x64")).await;
    assert_eq!(st, StatusCode::OK);
    assert!(body["launcher"].is_null());
}

#[tokio::test]
async fn session_unknown_key_then_rate_limited() {
    let e = env();
    put_build(&e.mem, &e.owner, "b1", Platform::WindowsX64, &["a"]);
    let bad = "kb1-AAAAAAAAAAAAAAAAAAAAAAAAAA";
    let (st, body) = post(&e.router, "/v1/session", session_body(bad, "windows-x64")).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    assert_eq!(body, json!({"error": "unknown_key"}));
    let (st, body) = post(&e.router, "/v1/session", session_body(bad, "windows-x64")).await;
    assert_eq!(st, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(body["error"], "rate_limited");
    assert!(body["retry_after"].is_u64());
    // even a good key from that IP is held back until the block expires
    let (st, _) = post(&e.router, "/v1/session", session_body(&e.key, "windows-x64")).await;
    assert_eq!(st, StatusCode::TOO_MANY_REQUESTS);
    e.clock.fetch_add(5, Ordering::SeqCst);
    let (st, _) = post(&e.router, "/v1/session", session_body(&e.key, "windows-x64")).await;
    assert_eq!(st, StatusCode::OK);
}

#[tokio::test]
async fn malformed_key_is_unknown_key() {
    let e = env();
    let (st, body) = post(&e.router, "/v1/session", session_body("garbage", "windows-x64")).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    assert_eq!(body["error"], "unknown_key");
}

#[tokio::test]
async fn session_revoked() {
    let e = env();
    put_build(&e.mem, &e.owner, "b1", Platform::WindowsX64, &["a"]);
    // works first, then is revoked through a separate connection (the CLI) while the gate runs
    let (st, _) = post(&e.router, "/v1/session", session_body(&e.key, "windows-x64")).await;
    assert_eq!(st, StatusCode::OK);
    KeyStore::open(&e.db).unwrap().revoke("Steve_1").unwrap();
    let (st, body) = post(&e.router, "/v1/session", session_body(&e.key, "windows-x64")).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    assert_eq!(body, json!({"error": "revoked"}));
}

#[tokio::test]
async fn ticket_revoked() {
    let e = env();
    put_build(&e.mem, &e.owner, "b1", Platform::WindowsX64, &["a"]);
    let (st, _) = post(&e.router, "/v1/ticket", ticket_body(&e.key, "b1")).await;
    assert_eq!(st, StatusCode::OK);
    KeyStore::open(&e.db).unwrap().revoke("Steve_1").unwrap();
    let (st, body) = post(&e.router, "/v1/ticket", ticket_body(&e.key, "b1")).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    assert_eq!(body["error"], "revoked");
}

#[tokio::test]
async fn ticket_outdated_build() {
    let e = env();
    put_build(&e.mem, &e.owner, "b2", Platform::WindowsX64, &["a"]);
    let (st, body) = post(&e.router, "/v1/ticket", ticket_body(&e.key, "b1")).await;
    assert_eq!(st, StatusCode::CONFLICT);
    assert_eq!(body, json!({"error": "outdated_build"}));
}

#[tokio::test]
async fn ticket_ok() {
    let e = env();
    put_build(&e.mem, &e.owner, "b1", Platform::WindowsX64, &["a"]);
    let (st, body) = post(&e.router, "/v1/ticket", ticket_body(&e.key, "b1")).await;
    assert_eq!(st, StatusCode::OK, "{body}");
    let r: TicketResponse = serde_json::from_value(body).unwrap();
    let c = TicketSigner::new([9u8; 32]).verify(&r.ticket, NOW + 1).unwrap();
    assert_eq!(c.nick, "Steve_1");
    assert_eq!(c.build, "b1");
    assert_eq!(c.platform, Platform::WindowsX64);
}

#[tokio::test]
async fn no_channel() {
    let e = env();
    let (st, body) = post(&e.router, "/v1/session", session_body(&e.key, "windows-x64")).await;
    assert_eq!(st, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body, json!({"error": "no_build"}));
    let (st, body) = post(&e.router, "/v1/ticket", ticket_body(&e.key, "b1")).await;
    assert_eq!(st, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["error"], "no_build");
}

#[tokio::test]
async fn session_unreleased_platform_no_build() {
    let e = env();
    // a fully valid signed linux pointer + manifest is in the bucket
    put_build(&e.mem, &e.owner, "b1", Platform::LinuxX64, &["a"]);
    let (st, body) = post(&e.router, "/v1/session", session_body(&e.key, "linux-x64")).await;
    assert_eq!(st, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["error"], "no_build");
}

#[tokio::test]
async fn ticket_unreleased_platform_no_build() {
    let e = env();
    put_build(&e.mem, &e.owner, "b1", Platform::LinuxX64, &["a"]);
    let body = json!({"key": e.key, "platform": "linux-x64", "installed_build": "b1"});
    let (st, body) = post(&e.router, "/v1/ticket", body).await;
    assert_eq!(st, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["error"], "no_build");
}

#[tokio::test]
async fn storage_outage_serves_last_good_for_five_minutes() {
    let e = env();
    put_build(&e.mem, &e.owner, "b1", Platform::WindowsX64, &["a"]);
    let (st, _) = post(&e.router, "/v1/session", session_body(&e.key, "windows-x64")).await;
    assert_eq!(st, StatusCode::OK);

    e.mem.set_failing(true);
    e.clock.fetch_add(60, Ordering::SeqCst);
    let (st, body) = post(&e.router, "/v1/session", session_body(&e.key, "windows-x64")).await;
    assert_eq!(st, StatusCode::OK, "stale value served during outage");
    assert_eq!(body["build"], "b1");

    e.clock.fetch_add(241, Ordering::SeqCst); // 301 s after the good fetch
    let (st, body) = post(&e.router, "/v1/session", session_body(&e.key, "windows-x64")).await;
    assert_eq!(st, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["error"], "no_build");

    e.mem.set_failing(false);
    let (st, _) = post(&e.router, "/v1/session", session_body(&e.key, "windows-x64")).await;
    assert_eq!(st, StatusCode::OK);
}

#[test]
fn keys_config_needs_only_data_dir() {
    let cfg: kubache_gate::config::KeysConfig = toml::from_str(
        "data_dir = \"/var/lib/gate\"
something_else = 1
[s3]
secret_key = \"x\"
",
    )
    .unwrap();
    assert!(cfg.keys_db_path().ends_with("keys.sqlite"));
    assert!(toml::from_str::<kubache_gate::config::KeysConfig>("x = 1").is_err());
}

#[tokio::test]
async fn unknown_platform_and_bad_json_are_bad_request() {
    let e = env();
    let (st, body) = post(&e.router, "/v1/session", session_body(&e.key, "amiga")).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(body, json!({"error": "bad_request"}));
    let (st, body) = post(&e.router, "/v1/session", json!({"nope": 1})).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"], "bad_request");
    let (st, _) = post(&e.router, "/v1/ticket", json!([1, 2])).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn bad_signature_in_bucket() {
    let e = env();
    // manifest signed by a stranger
    let stranger = SigningKey::from_bytes(&[2u8; 32]);
    put_build(&e.mem, &stranger, "b1", Platform::WindowsX64, &["a"]);
    let (st, body) = post(&e.router, "/v1/session", session_body(&e.key, "windows-x64")).await;
    assert_eq!(st, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["error"], "no_build");

    // pointer signed by the owner, manifest by a stranger
    let e = env();
    set_pointer(&e.mem, &e.owner, "b1", Platform::WindowsX64);
    let m = manifest("b1", Platform::WindowsX64, &["a"]);
    e.mem.put(
        &s3_keys::manifest("b1", Platform::WindowsX64),
        serde_json::to_vec(&sign(&m, &stranger, "o1")).unwrap(),
    );
    let (st, _) = post(&e.router, "/v1/session", session_body(&e.key, "windows-x64")).await;
    assert_eq!(st, StatusCode::SERVICE_UNAVAILABLE);

    // tampered payload
    let e = env();
    put_build(&e.mem, &e.owner, "b1", Platform::WindowsX64, &["a"]);
    let key = s3_keys::manifest("b1", Platform::WindowsX64);
    let mut signed: Signed = {
        let m = manifest("b1", Platform::WindowsX64, &["a"]);
        sign(&m, &e.owner, "o1")
    };
    let evil = manifest("b1", Platform::WindowsX64, &["evil"]);
    signed.payload = sign(&evil, &e.owner, "o1").payload;
    e.mem.put(&key, serde_json::to_vec(&signed).unwrap());
    let (st, _) = post(&e.router, "/v1/session", session_body(&e.key, "windows-x64")).await;
    assert_eq!(st, StatusCode::SERVICE_UNAVAILABLE);
}

#[tokio::test]
async fn manifest_not_matching_pointer_is_no_build() {
    let e = env();
    // pointer says b1, the manifest file holds a validly signed b2
    set_pointer(&e.mem, &e.owner, "b1", Platform::WindowsX64);
    let m = manifest("b2", Platform::WindowsX64, &["a"]);
    e.mem.put(
        &s3_keys::manifest("b1", Platform::WindowsX64),
        serde_json::to_vec(&sign(&m, &e.owner, "o1")).unwrap(),
    );
    let (st, _) = post(&e.router, "/v1/session", session_body(&e.key, "windows-x64")).await;
    assert_eq!(st, StatusCode::SERVICE_UNAVAILABLE);

    // right build, wrong platform inside
    let e = env();
    set_pointer(&e.mem, &e.owner, "b1", Platform::WindowsX64);
    let m = manifest("b1", Platform::MacosArm64, &["a"]);
    e.mem.put(
        &s3_keys::manifest("b1", Platform::WindowsX64),
        serde_json::to_vec(&sign(&m, &e.owner, "o1")).unwrap(),
    );
    let (st, _) = post(&e.router, "/v1/session", session_body(&e.key, "windows-x64")).await;
    assert_eq!(st, StatusCode::SERVICE_UNAVAILABLE);
}

#[tokio::test]
async fn invalid_manifest_is_no_build() {
    let e = env();
    let mut m = manifest("b1", Platform::WindowsX64, &["a"]);
    m.files[0].path = "../evil".into();
    m.launch = "../evil".into();
    e.mem.put(
        &s3_keys::manifest("b1", Platform::WindowsX64),
        serde_json::to_vec(&sign(&m, &e.owner, "o1")).unwrap(),
    );
    set_pointer(&e.mem, &e.owner, "b1", Platform::WindowsX64);
    let (st, _) = post(&e.router, "/v1/session", session_body(&e.key, "windows-x64")).await;
    assert_eq!(st, StatusCode::SERVICE_UNAVAILABLE);
}

#[tokio::test]
async fn channel_flip_seen_after_cache() {
    let e = env();
    put_build(&e.mem, &e.owner, "b1", Platform::WindowsX64, &["a"]);
    let (_, body) = post(&e.router, "/v1/session", session_body(&e.key, "windows-x64")).await;
    assert_eq!(body["build"], "b1");

    put_build(&e.mem, &e.owner, "b2", Platform::WindowsX64, &["a"]);
    e.clock.fetch_add(29, Ordering::SeqCst);
    let (_, body) = post(&e.router, "/v1/session", session_body(&e.key, "windows-x64")).await;
    assert_eq!(body["build"], "b1", "still cached at 29 s");

    e.clock.fetch_add(1, Ordering::SeqCst);
    let (_, body) = post(&e.router, "/v1/session", session_body(&e.key, "windows-x64")).await;
    assert_eq!(body["build"], "b2", "refreshed at 30 s");
}

#[test]
fn gate_config_debug_redacts_s3_secret() {
    let cfg: kubache_gate::config::GateConfig = toml::from_str(
        r#"
        api_listen = "0.0.0.0:8443"
        game_listen = "0.0.0.0:25565"
        upstream = "127.0.0.1:25566"
        data_dir = "/var/lib/gate"
        channel = "alpha"
        owner_keys = [{ id = "o1", key = "AAAA" }]
        [s3]
        endpoint = "https://s3.example"
        region = "ru-3"
        bucket = "b"
        access_key = "AK"
        secret_key = "TOPSECRET"
        "#,
    )
    .unwrap();
    assert_eq!(cfg.presign_ttl_secs, 3600);
    assert!(!format!("{cfg:?}").contains("TOPSECRET"));
}

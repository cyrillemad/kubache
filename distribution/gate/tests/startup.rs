use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use dist_format::{
    ChannelPointer, FileEntry, Manifest, PackEntry, Platform, S3Config, Signed,
    s3_keys, sha256_hex, sign,
};
use ed25519_dalek::SigningKey;
use kubache_gate::config::{GateConfig, OwnerKeyConfig};
use kubache_gate::source::{MemReader, system_clock};
use kubache_gate::startup::{ApiLimits, Deps, open_keys, start};
use kubache_gate::tls::{load_or_create_identity, load_or_create_ticket_secret};
use rustls::pki_types::{CertificateDer, ServerName};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;
use tokio_rustls::TlsConnector;

fn owner_b64(sk: &SigningKey) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(sk.verifying_key().to_bytes())
}

#[test]
fn identity_created_once() {
    let dir = TempDir::new().unwrap();
    let a = load_or_create_identity(dir.path()).unwrap();
    let b = load_or_create_identity(dir.path()).unwrap();
    assert_eq!(a.cert_sha256, b.cert_sha256);
    assert_eq!(a.cert_der, b.cert_der);
    assert_eq!(a.key_der, b.key_der);
    assert_eq!(a.cert_sha256.len(), 64);
    assert_eq!(a.cert_sha256, a.cert_sha256.to_lowercase());
    assert_eq!(a.cert_sha256, sha256_hex(&a.cert_der));
    assert!(dir.path().join("tls.crt").exists());
    assert!(dir.path().join("tls.key").exists());
    // no temp files left behind
    let names: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names.len(), 2, "{names:?}");
}

#[test]
fn identity_half_present_refuses() {
    for victim in ["tls.crt", "tls.key"] {
        let dir = TempDir::new().unwrap();
        load_or_create_identity(dir.path()).unwrap();
        std::fs::remove_file(dir.path().join(victim)).unwrap();
        let err = load_or_create_identity(dir.path()).unwrap_err().to_string();
        assert!(err.contains("tls.crt") && err.contains("tls.key"), "{err}");
        // nothing was regenerated
        assert!(!dir.path().join(victim).exists());
    }
}

#[test]
fn identity_garbage_is_an_error() {
    let dir = TempDir::new().unwrap();
    std::fs::write(dir.path().join("tls.crt"), "not a cert").unwrap();
    std::fs::write(dir.path().join("tls.key"), "not a key").unwrap();
    assert!(load_or_create_identity(dir.path()).is_err());
}

#[test]
fn secret_created_once() {
    let dir = TempDir::new().unwrap();
    let a = load_or_create_ticket_secret(dir.path()).unwrap();
    let b = load_or_create_ticket_secret(dir.path()).unwrap();
    assert_eq!(a, b);
    assert_ne!(a, [0u8; 32]);
    assert_eq!(std::fs::read(dir.path().join("ticket.secret")).unwrap().len(), 32);
}

#[test]
fn secret_wrong_length_is_an_error_and_untouched() {
    let dir = TempDir::new().unwrap();
    let p = dir.path().join("ticket.secret");
    std::fs::write(&p, b"short").unwrap();
    let err = load_or_create_ticket_secret(dir.path()).unwrap_err().to_string();
    assert!(err.contains("ticket.secret"), "{err}");
    assert_eq!(std::fs::read(&p).unwrap(), b"short");
}

#[cfg(unix)]
#[test]
fn unix_permissions_0600() {
    use std::os::unix::fs::PermissionsExt;
    let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    let dir = TempDir::new().unwrap();
    let data = dir.path().join("data");
    let _store = open_keys(&data).unwrap();
    load_or_create_identity(&data).unwrap();
    load_or_create_ticket_secret(&data).unwrap();
    assert_eq!(mode(&data), 0o700);
    for f in ["tls.crt", "tls.key", "ticket.secret", "keys.sqlite"] {
        assert_eq!(mode(&data.join(f)), 0o600, "{f}");
    }
}

#[test]
fn example_config_parses() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("gate.example.toml");
    let cfg = GateConfig::load(&path).unwrap();
    assert_eq!(cfg.channel, "alpha");
    assert_eq!(cfg.upstream, "127.0.0.1:25565".parse::<SocketAddr>().unwrap());
    assert_eq!(cfg.s3.bucket, "sample");
    assert!(!cfg.owner_keys.is_empty());
    assert_eq!(cfg.s3.access_key, "CHANGE_ME");
    cfg.owner_keys().expect_err("placeholder owner key must not be a valid key");
}

fn put_build(mem: &MemReader, sk: &SigningKey, build: &str, platform: Platform) {
    let pack = PackEntry { id: sha256_hex(b"p"), size: 10 };
    let m = Manifest {
        format: 1,
        build: build.into(),
        platform,
        launch: "bin/game".into(),
        files: vec![FileEntry {
            path: "bin/game".into(),
            size: 1,
            sha256: sha256_hex(b"g"),
            exec: true,
            pack: pack.id.clone(),
        }],
        packs: vec![pack],
    };
    let signed: Signed = sign(&m, sk, "o1");
    mem.put(&s3_keys::manifest(build, platform), serde_json::to_vec(&signed).unwrap());
    let p = ChannelPointer { format: 1, channel: "alpha".into(), platform, build: build.into() };
    mem.put(&s3_keys::channel("alpha", platform), serde_json::to_vec(&sign(&p, sk, "o1")).unwrap());
}

fn preamble(ticket: &str) -> Vec<u8> {
    let mut v = b"KBG1".to_vec();
    v.extend((ticket.len() as u16).to_be_bytes());
    v.extend(ticket.as_bytes());
    v
}

fn intention(intent: u8) -> Vec<u8> {
    let mut body = vec![0x00, 0x89, 0x06, 9];
    body.extend(b"127.0.0.1");
    body.extend(25565u16.to_be_bytes());
    body.push(intent);
    let mut f = vec![body.len() as u8];
    f.extend(body);
    f
}

fn hello(name: &str) -> Vec<u8> {
    let mut body = vec![0x00, name.len() as u8];
    body.extend(name.as_bytes());
    body.extend([7u8; 16]);
    let mut f = vec![body.len() as u8];
    f.extend(body);
    f
}

#[allow(deprecated)] // same as the game tests
fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

async fn game_enter(addr: SocketAddr, cert: Vec<u8>, ticket: &str) -> (u8, tokio_rustls::client::TlsStream<TcpStream>) {
    let mut roots = rustls::RootCertStore::empty();
    roots.add(CertificateDer::from(cert)).unwrap();
    let cfg = rustls::ClientConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    let tcp = TcpStream::connect(addr).await.unwrap();
    let mut s = TlsConnector::from(Arc::new(cfg))
        .connect(ServerName::try_from("kubache-gate").unwrap(), tcp)
        .await
        .unwrap();
    s.write_all(&preamble(ticket)).await.unwrap();
    let mut code = [0u8; 1];
    timeout(Duration::from_secs(5), s.read_exact(&mut code)).await.unwrap().unwrap();
    (code[0], s)
}

/// The whole app on ephemeral ports: a ticket from the HTTP API passes the game entry (one
/// shared signer secret) and cannot be used twice (one shared replay guard).
#[tokio::test]
async fn api_ticket_passes_game_entry() {
    let dir = TempDir::new().unwrap();
    let data_dir = dir.path().join("data");
    let owner = SigningKey::from_bytes(&[1u8; 32]);
    let mem = Arc::new(MemReader::new());
    put_build(&mem, &owner, "b1", Platform::WindowsX64);

    let key = open_keys(&data_dir).unwrap().add("Cyrille").unwrap();

    // fake upstream that echoes
    let up = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream = up.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let (mut s, _) = up.accept().await.unwrap();
            tokio::spawn(async move {
                let mut b = [0u8; 4096];
                while let Ok(n) = s.read(&mut b).await {
                    if n == 0 || s.write_all(&b[..n]).await.is_err() {
                        break;
                    }
                }
            });
        }
    });

    let cfg = GateConfig {
        api_listen: "127.0.0.1:0".parse().unwrap(),
        game_listen: "127.0.0.1:0".parse().unwrap(),
        upstream,
        data_dir: data_dir.clone(),
        channel: "alpha".into(),
        owner_keys: vec![OwnerKeyConfig {
            id: "o1".into(),
            key: owner_b64(&owner),
        }],
        presign_ttl_secs: 3600,
        s3: S3Config {
            endpoint: "http://127.0.0.1:1".into(),
            region: "r".into(),
            bucket: "b".into(),
            access_key: "a".into(),
            secret_key: "s".into(),
            path_style: true,
        },
    };
    let deps = Deps {
        reader: mem.clone(),
        clock: system_clock(),
        revoke_poll: Duration::from_secs(5),
        limits: ApiLimits::default(),
    };
    let running = start(cfg, deps).await.unwrap();
    let identity = load_or_create_identity(&data_dir).unwrap();
    assert_eq!(running.cert_sha256, identity.cert_sha256);

    // The API speaks TLS with the same certificate as the game entry.
    let http = reqwest::Client::builder()
        .tls_built_in_root_certs(false)
        .add_root_certificate(reqwest::Certificate::from_der(&identity.cert_der).unwrap())
        .resolve("kubache-gate", running.api_addr)
        .build()
        .unwrap();
    let plain = reqwest::Client::new()
        .post(format!("http://{}/v1/ticket", running.api_addr))
        .send()
        .await;
    assert!(plain.is_err() || !plain.unwrap().status().is_success(), "plain HTTP must not work");
    let body = serde_json::json!({"key": key, "platform": "windows-x64", "installed_build": "b1"});
    let resp = http
        .post(format!("https://kubache-gate:{}/v1/ticket", running.api_addr.port()))
        .header("content-type", "application/json")
        .body(body.to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    let v: serde_json::Value = serde_json::from_slice(&resp.bytes().await.unwrap()).unwrap();
    let ticket = v["ticket"].as_str().unwrap().to_string();

    let (code, mut s) = game_enter(running.game_addr, identity.cert_der.clone(), &ticket).await;
    assert_eq!(code, 0);
    let mut sent = intention(2);
    sent.extend(hello("Cyrille"));
    s.write_all(&sent).await.unwrap();
    let mut echoed = vec![0u8; sent.len()];
    timeout(Duration::from_secs(5), s.read_exact(&mut echoed)).await.unwrap().unwrap();
    assert_eq!(echoed, sent);

    // the same ticket again: replay
    let (code, _s2) = game_enter(running.game_addr, identity.cert_der, &ticket).await;
    assert_eq!(code, 3);

    let api_addr = running.api_addr;
    running.shutdown().await;
    // API listener is gone after shutdown
    assert!(
        timeout(Duration::from_secs(5), TcpStream::connect(api_addr))
            .await
            .unwrap()
            .is_err()
    );
}

#[tokio::test]
async fn bind_failure_is_an_error() {
    let dir = TempDir::new().unwrap();
    let taken = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = taken.local_addr().unwrap();
    let owner = SigningKey::from_bytes(&[1u8; 32]);
    let cfg = GateConfig {
        api_listen: addr,
        game_listen: "127.0.0.1:0".parse().unwrap(),
        upstream: "127.0.0.1:1".parse().unwrap(),
        data_dir: dir.path().join("d"),
        channel: "alpha".into(),
        owner_keys: vec![OwnerKeyConfig {
            id: "o1".into(),
            key: owner_b64(&owner),
        }],
        presign_ttl_secs: 60,
        s3: S3Config {
            endpoint: "http://127.0.0.1:1".into(),
            region: "r".into(),
            bucket: "b".into(),
            access_key: "a".into(),
            secret_key: "s".into(),
            path_style: true,
        },
    };
    let deps = Deps {
        reader: Arc::new(MemReader::new()),
        clock: system_clock(),
        revoke_poll: Duration::from_secs(5),
        limits: ApiLimits::default(),
    };
    let err = match start(cfg, deps).await {
        Ok(_) => panic!("must fail"),
        Err(e) => e.to_string(),
    };
    assert!(err.contains(&addr.to_string()), "{err}");
}

// ---- final review I5: the API port cannot be held open by one host ----

async fn start_with(limits: ApiLimits) -> (TempDir, kubache_gate::startup::Running, Vec<u8>) {
    let dir = TempDir::new().unwrap();
    let data_dir = dir.path().join("data");
    let owner = SigningKey::from_bytes(&[1u8; 32]);
    let cfg = GateConfig {
        api_listen: "127.0.0.1:0".parse().unwrap(),
        game_listen: "127.0.0.1:0".parse().unwrap(),
        upstream: "127.0.0.1:1".parse().unwrap(),
        data_dir: data_dir.clone(),
        channel: "alpha".into(),
        owner_keys: vec![OwnerKeyConfig { id: "o1".into(), key: owner_b64(&owner) }],
        presign_ttl_secs: 60,
        s3: S3Config {
            endpoint: "http://127.0.0.1:1".into(),
            region: "r".into(),
            bucket: "b".into(),
            access_key: "a".into(),
            secret_key: "s".into(),
            path_style: true,
        },
    };
    let deps = Deps { reader: Arc::new(MemReader::new()), clock: system_clock(), revoke_poll: Duration::from_secs(5), limits };
    let running = start(cfg, deps).await.unwrap();
    let cert = load_or_create_identity(&data_dir).unwrap().cert_der;
    (dir, running, cert)
}

async fn tls_to(addr: SocketAddr, cert: Vec<u8>) -> tokio_rustls::client::TlsStream<TcpStream> {
    let mut roots = rustls::RootCertStore::empty();
    roots.add(CertificateDer::from(cert)).unwrap();
    let cfg = rustls::ClientConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    let tcp = TcpStream::connect(addr).await.unwrap();
    TlsConnector::from(Arc::new(cfg)).connect(ServerName::try_from("kubache-gate").unwrap(), tcp).await.unwrap()
}

#[tokio::test]
async fn api_header_read_timeout_closes_slow_clients() {
    let limits = ApiLimits { header_read_timeout: Duration::from_millis(300), ..ApiLimits::default() };
    let (_d, running, cert) = start_with(limits).await;
    let mut s = tls_to(running.api_addr, cert).await;
    // Headers that never end.
    s.write_all(b"POST /v1/ticket HTTP/1.1\r\nHost: kubache-gate\r\n").await.unwrap();
    let mut b = [0u8; 256];
    let r = timeout(Duration::from_secs(5), s.read(&mut b)).await.expect("closed by the header timeout");
    assert!(matches!(r, Ok(0) | Err(_)) || b.starts_with(b"HTTP/1.1 408"), "{r:?}");
    running.shutdown().await;
}

#[tokio::test]
async fn api_one_ip_cannot_take_every_slot() {
    let (_d, running, cert) = start_with(ApiLimits::default()).await;
    let mut held = Vec::new();
    for _ in 0..ApiLimits::default().max_per_ip {
        held.push(TcpStream::connect(running.api_addr).await.unwrap());
    }
    let mut extra = TcpStream::connect(running.api_addr).await.unwrap();
    let mut b = [0u8; 1];
    let r = timeout(Duration::from_secs(3), extra.read(&mut b)).await.expect("closed at once");
    assert!(matches!(r, Ok(0) | Err(_)), "{r:?}");
    assert!(timeout(Duration::from_millis(300), held[0].read(&mut b)).await.is_err(), "held ones stay");
    held.pop();
    tokio::time::sleep(Duration::from_millis(300)).await;
    // A freed slot serves a real request again.
    let mut s = tls_to(running.api_addr, cert).await;
    s.write_all(b"GET /nope HTTP/1.1\r\nHost: kubache-gate\r\n\r\n").await.unwrap();
    let mut resp = [0u8; 12];
    timeout(Duration::from_secs(5), s.read_exact(&mut resp)).await.unwrap().unwrap();
    assert!(resp.starts_with(b"HTTP/1.1 "), "{resp:?}");
    drop(held);
    running.shutdown().await;
}

#[tokio::test]
async fn shutdown_has_a_deadline() {
    let limits = ApiLimits { shutdown_grace: Duration::from_millis(300), ..ApiLimits::default() };
    let (_d, running, cert) = start_with(limits).await;
    // A client mid-request (headers not finished) and a raw socket that never speaks TLS.
    let mut slow = tls_to(running.api_addr, cert).await;
    slow.write_all(b"POST /v1/ticket HTTP/1.1\r\n").await.unwrap();
    let _raw = TcpStream::connect(running.api_addr).await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    timeout(Duration::from_secs(3), running.shutdown()).await.expect("shutdown is bounded");
}

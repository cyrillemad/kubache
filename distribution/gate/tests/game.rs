use std::net::SocketAddr;
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use dist_format::{
    ChannelPointer, FileEntry, Manifest, OwnerKey, PackEntry, Platform, Signed, s3_keys,
    sha256_hex, sign,
};
use ed25519_dalek::SigningKey;
use kubache_gate::game::{GameState, MAX_PER_IP, serve_game};
use kubache_gate::keys::KeyStore;
use kubache_gate::mc;
use kubache_gate::source::{ChannelSource, Clock, MemReader};
use kubache_gate::ticket::{ReplayGuard, TicketSigner};
use rustls::pki_types::{PrivateKeyDer, ServerName};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio::time::timeout;
use tokio_rustls::{TlsAcceptor, TlsConnector};

const CHANNEL: &str = "alpha";
const SECRET: [u8; 32] = [9u8; 32];
const UUID: [u8; 16] = [7u8; 16];

type Client = tokio_rustls::client::TlsStream<TcpStream>;

struct Env {
    gate: SocketAddr,
    cert: rustls::pki_types::CertificateDer<'static>,
    signer: TicketSigner,
    offset: Arc<AtomicI64>,
    upstream_rx: mpsc::UnboundedReceiver<Vec<u8>>,
    upstream_conns: Arc<AtomicUsize>,
    state: Arc<GameState>,
    db: std::path::PathBuf,
    mem: Arc<MemReader>,
    _dir: TempDir,
}

#[allow(deprecated)] // the replacement adds post-quantum groups the test does not need
fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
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
    let p = ChannelPointer { format: 1, channel: CHANNEL.into(), platform, build: build.into() };
    mem.put(&s3_keys::channel(CHANNEL, platform), serde_json::to_vec(&sign(&p, sk, "o1")).unwrap());
}

async fn env(revoke_poll: Duration) -> Env {
    let dir = TempDir::new().unwrap();
    let db = dir.path().join("keys.sqlite");
    let store = KeyStore::open(&db).unwrap();
    store.add("Cyrille").unwrap();
    let mem = Arc::new(MemReader::new());
    let owner = SigningKey::from_bytes(&[1u8; 32]);
    put_build(&mem, &owner, "b1", Platform::WindowsX64);
    let offset = Arc::new(AtomicI64::new(0));
    let o = offset.clone();
    let clock: Clock = Arc::new(move || now_secs() + o.load(Ordering::SeqCst));

    // fake upstream: records the bytes it gets and echoes them back
    let up = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream = up.local_addr().unwrap();
    let (tx, upstream_rx) = mpsc::unbounded_channel();
    let upstream_conns = Arc::new(AtomicUsize::new(0));
    let uc = upstream_conns.clone();
    tokio::spawn(async move {
        loop {
            let (mut s, _) = up.accept().await.unwrap();
            uc.fetch_add(1, Ordering::SeqCst);
            let tx = tx.clone();
            tokio::spawn(async move {
                let mut b = [0u8; 4096];
                loop {
                    match s.read(&mut b).await {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            let _ = tx.send(b[..n].to_vec());
                            if s.write_all(&b[..n]).await.is_err() {
                                break;
                            }
                        }
                    }
                }
            });
        }
    });

    let ck = rcgen::generate_simple_self_signed(vec!["localhost".to_string()]).unwrap();
    let cert = ck.cert.der().clone();
    let key = PrivateKeyDer::try_from(ck.signing_key.serialize_der()).unwrap();
    let cfg = rustls::ServerConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![cert.clone()], key)
        .unwrap();
    let acceptor = TlsAcceptor::from(Arc::new(cfg));

    let owner_keys = vec![OwnerKey { id: "o1".into(), key: owner.verifying_key() }];
    let state = Arc::new(GameState::new(
        Arc::new(Mutex::new(store)),
        Arc::new(ChannelSource::new(mem.clone(), CHANNEL.into(), owner_keys, clock.clone())),
        TicketSigner::new(SECRET),
        ReplayGuard::new(),
        clock,
        upstream,
        revoke_poll,
    ));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let gate = listener.local_addr().unwrap();
    tokio::spawn(serve_game(listener, acceptor, state.clone()));
    Env {
        gate,
        cert,
        signer: TicketSigner::new(SECRET),
        offset,
        upstream_rx,
        upstream_conns,
        state,
        db,
        mem,
        _dir: dir,
    }
}

impl Env {
    fn ticket(&self, nick: &str, build: &str) -> String {
        let now = now_secs() + self.offset.load(Ordering::SeqCst);
        self.signer.issue(nick, build, Platform::WindowsX64, now)
    }

    async fn connect(&self) -> Client {
        let mut roots = rustls::RootCertStore::empty();
        roots.add(self.cert.clone()).unwrap();
        let cfg = rustls::ClientConfig::builder_with_provider(provider())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
        let tcp = TcpStream::connect(self.gate).await.unwrap();
        TlsConnector::from(Arc::new(cfg))
            .connect(ServerName::try_from("localhost").unwrap(), tcp)
            .await
            .unwrap()
    }

    /// Connects, sends the preamble and returns the stream with the gate's code.
    async fn enter(&self, ticket: &str) -> (Client, u8) {
        let mut s = self.connect().await;
        s.write_all(&preamble(ticket)).await.unwrap();
        let mut code = [0u8; 1];
        timeout(Duration::from_secs(5), s.read_exact(&mut code)).await.unwrap().unwrap();
        (s, code[0])
    }

    async fn upstream_bytes(&mut self, want: usize) -> Vec<u8> {
        let mut got = Vec::new();
        while got.len() < want {
            let chunk = timeout(Duration::from_secs(5), self.upstream_rx.recv())
                .await
                .expect("upstream silent")
                .unwrap();
            got.extend(chunk);
        }
        got
    }
}

fn preamble(ticket: &str) -> Vec<u8> {
    let mut v = b"KBG1".to_vec();
    v.extend((ticket.len() as u16).to_be_bytes());
    v.extend(ticket.as_bytes());
    v
}

fn intention(intent: u8) -> Vec<u8> {
    // id 0, protocol 777 (0x89 0x06), "127.0.0.1", port 25565, intent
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
    body.extend(UUID);
    let mut f = vec![body.len() as u8];
    f.extend(body);
    f
}

async fn read_until_closed(s: &mut Client) -> Vec<u8> {
    let mut out = Vec::new();
    let mut b = [0u8; 256];
    loop {
        match timeout(Duration::from_secs(5), s.read(&mut b)).await.expect("not closed") {
            Ok(0) | Err(_) => return out,
            Ok(n) => out.extend(&b[..n]),
        }
    }
}

#[test]
fn mc_frames_parse() {
    let i = intention(2);
    assert_eq!(i[..4], [16, 0x00, 0x89, 0x06]);
    let (n, body) = mc::read_frame(&i).unwrap().unwrap();
    assert_eq!(n, 17);
    assert_eq!(body, &i[1..]);
    let p = mc::parse_intention(&body).unwrap();
    assert_eq!((p.protocol, p.host.as_str(), p.port, p.intent), (777, "127.0.0.1", 25565, 2));

    let h = hello("Cyrille");
    assert_eq!(h[..3], [25, 0x00, 7]);
    let (n, body) = mc::read_frame(&h).unwrap().unwrap();
    assert_eq!(n, 26);
    assert_eq!(mc::parse_login_hello(&body).unwrap(), "Cyrille");

    // incomplete frame, oversized frame, wrong ids, long strings
    assert_eq!(mc::read_frame(&i[..5]), Ok(None));
    assert_eq!(mc::read_frame(&[]), Ok(None));
    assert!(mc::read_frame(&[0x80, 0x40, 1, 2]).is_err()); // length 8192
    assert!(mc::parse_intention(&[0x01, 0x00]).is_err());
    assert!(mc::parse_login_hello(&hello("A234567890123456789")[1..]).is_err());
    let mut truncated = vec![0x00, 0x89, 0x06, 0xFF, 0x01]; // host length 255, then too few bytes
    truncated.extend(vec![b'a'; 100]);
    assert!(mc::parse_intention(&truncated).is_err());
    let mut host_256 = vec![0x00, 0x89, 0x06, 0x80, 0x02]; // host length 256 chars
    host_256.extend(vec![b'a'; 256]);
    host_256.extend([0x63, 0xDD, 1]);
    assert!(mc::parse_intention(&host_256).is_err());

    let d = mc::login_disconnect("x");
    let json = br#"{"text":"x"}"#;
    let mut want = vec![(json.len() + 2) as u8, 0x00, json.len() as u8];
    want.extend(json);
    assert_eq!(d, want);
}

/// Final review I5: one host cannot hold every game slot. Raw TCP connections that never
/// start TLS hold their slot for the handshake timeout; past the per-IP cap the gate closes
/// new ones at once.
#[tokio::test]
async fn one_ip_cannot_take_every_slot() {
    let e = env(Duration::from_secs(60)).await;
    let mut held = Vec::new();
    for _ in 0..MAX_PER_IP {
        held.push(TcpStream::connect(e.gate).await.unwrap());
    }
    let mut extra = TcpStream::connect(e.gate).await.unwrap();
    let mut b = [0u8; 1];
    let r = timeout(Duration::from_secs(3), extra.read(&mut b)).await.expect("closed at once");
    assert!(matches!(r, Ok(0) | Err(_)), "{r:?}");
    // The held ones are still waiting for their handshake.
    assert!(timeout(Duration::from_millis(300), held[0].read(&mut b)).await.is_err());
    // A freed slot lets a real client in again.
    held.pop();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let (_s, code) = e.enter(&e.ticket("Cyrille", "b1")).await;
    assert_eq!(code, 0);
}

#[tokio::test]
async fn login_passes_bytes_verbatim() {
    let mut e = env(Duration::from_secs(5)).await;
    let (mut s, code) = e.enter(&e.ticket("Cyrille", "b1")).await;
    assert_eq!(code, 0);
    let mut sent = intention(2);
    sent.extend(hello("Cyrille"));
    s.write_all(&sent).await.unwrap();
    assert_eq!(e.upstream_bytes(sent.len()).await, sent);
    // echo both ways
    s.write_all(b"ping").await.unwrap();
    let mut echoed = vec![0u8; sent.len()];
    s.read_exact(&mut echoed).await.unwrap();
    assert_eq!(echoed, sent);
    let mut b = [0u8; 4];
    s.read_exact(&mut b).await.unwrap();
    assert_eq!(&b, b"ping");
    assert_eq!(e.upstream_conns.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn login_bytes_beyond_hello_are_forwarded() {
    let mut e = env(Duration::from_secs(5)).await;
    let (mut s, code) = e.enter(&e.ticket("Cyrille", "b1")).await;
    assert_eq!(code, 0);
    let mut sent = intention(2);
    sent.extend(hello("Cyrille"));
    sent.extend([0xAA, 0xBB, 0xCC]);
    s.write_all(&sent).await.unwrap();
    assert_eq!(e.upstream_bytes(sent.len()).await, sent);
}

#[tokio::test]
async fn wrong_nick_disconnects() {
    let e = env(Duration::from_secs(5)).await;
    let (mut s, code) = e.enter(&e.ticket("Cyrille", "b1")).await;
    assert_eq!(code, 0);
    let mut sent = intention(2);
    sent.extend(hello("Other"));
    s.write_all(&sent).await.unwrap();
    let got = read_until_closed(&mut s).await;
    assert_eq!(got, mc::login_disconnect("Ник не совпадает с ключом"));
    assert_eq!(e.upstream_conns.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn status_ping_passes() {
    let mut e = env(Duration::from_secs(5)).await;
    let (mut s, code) = e.enter(&e.ticket("Cyrille", "b1")).await;
    assert_eq!(code, 0);
    let mut sent = intention(1);
    sent.extend([1, 0x00]); // Status Request
    s.write_all(&sent).await.unwrap();
    assert_eq!(e.upstream_bytes(sent.len()).await, sent);
    // a reconnect needs its own ticket and works
    let (_s2, code2) = e.enter(&e.ticket("Cyrille", "b1")).await;
    assert_eq!(code2, 0);
}

#[tokio::test]
async fn replayed_ticket_code_3() {
    let e = env(Duration::from_secs(5)).await;
    let t = e.ticket("Cyrille", "b1");
    let (_s, code) = e.enter(&t).await;
    assert_eq!(code, 0);
    let (mut s2, code) = e.enter(&t).await;
    assert_eq!(code, 3);
    assert!(read_until_closed(&mut s2).await.is_empty());
}

#[tokio::test]
async fn expired_ticket_code_2() {
    let e = env(Duration::from_secs(5)).await;
    let t = e.ticket("Cyrille", "b1");
    e.offset.store(200, Ordering::SeqCst);
    let (mut s, code) = e.enter(&t).await;
    assert_eq!(code, 2);
    assert!(read_until_closed(&mut s).await.is_empty());
    assert_eq!(e.upstream_conns.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn old_build_code_4() {
    let e = env(Duration::from_secs(5)).await;
    let (_s, code) = e.enter(&e.ticket("Cyrille", "b0")).await;
    assert_eq!(code, 4);
    // an unreleased platform has no build either
    let t = e.signer.issue("Cyrille", "b1", Platform::LinuxX64, now_secs());
    let (_s, code) = e.enter(&t).await;
    assert_eq!(code, 4);
}

#[tokio::test]
async fn storage_error_code_6() {
    let e = env(Duration::from_secs(5)).await;
    e.mem.set_failing(true);
    let (_s, code) = e.enter(&e.ticket("Cyrille", "b1")).await;
    assert_eq!(code, 6);
}

#[tokio::test]
async fn bad_ticket_and_missing_nick() {
    let e = env(Duration::from_secs(5)).await;
    let (_s, code) = e.enter("garbage.ticket").await;
    assert_eq!(code, 1);
    // forged: signed with another secret
    let other = TicketSigner::new([1u8; 32]);
    let (_s, code) = e.enter(&other.issue("Cyrille", "b1", Platform::WindowsX64, now_secs())).await;
    assert_eq!(code, 1);
    // valid ticket, nick not in the key database
    let (_s, code) = e.enter(&e.ticket("Nobody", "b1")).await;
    assert_eq!(code, 5);
}

#[tokio::test]
async fn revoked_code_5() {
    let e = env(Duration::from_secs(5)).await;
    KeyStore::open(&e.db).unwrap().revoke("Cyrille").unwrap();
    let (mut s, code) = e.enter(&e.ticket("Cyrille", "b1")).await;
    assert_eq!(code, 5);
    assert!(read_until_closed(&mut s).await.is_empty());
    assert_eq!(e.upstream_conns.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn bad_magic_code_1() {
    let e = env(Duration::from_secs(5)).await;
    for pre in [b"XXXX\x00\x05hello".to_vec(), b"KBG1\x00\x00".to_vec(), b"KBG1\xFF\xFF".to_vec()] {
        let mut s = e.connect().await;
        s.write_all(&pre).await.unwrap();
        let mut code = [0u8; 1];
        timeout(Duration::from_secs(5), s.read_exact(&mut code)).await.unwrap().unwrap();
        assert_eq!(code[0], 1);
        assert!(read_until_closed(&mut s).await.is_empty());
    }
    assert_eq!(e.upstream_conns.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn oversized_frame_closes() {
    let e = env(Duration::from_secs(5)).await;
    let (mut s, code) = e.enter(&e.ticket("Cyrille", "b1")).await;
    assert_eq!(code, 0);
    s.write_all(&[0x88, 0x27]).await.unwrap(); // frame length 5000 > 4096
    s.write_all(&[0u8; 100]).await.unwrap();
    assert!(read_until_closed(&mut s).await.is_empty());
    assert_eq!(e.upstream_conns.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn transfer_intent_closes_without_upstream() {
    let e = env(Duration::from_secs(5)).await;
    let (mut s, code) = e.enter(&e.ticket("Cyrille", "b1")).await;
    assert_eq!(code, 0);
    s.write_all(&intention(3)).await.unwrap();
    assert!(read_until_closed(&mut s).await.is_empty());
    assert_eq!(e.upstream_conns.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn revoke_kills_live_connection() {
    let mut e = env(Duration::from_millis(100)).await;
    let (mut s, code) = e.enter(&e.ticket("Cyrille", "b1")).await;
    assert_eq!(code, 0);
    let mut sent = intention(2);
    sent.extend(hello("Cyrille"));
    s.write_all(&sent).await.unwrap();
    e.upstream_bytes(sent.len()).await;
    let mut echoed = vec![0u8; sent.len()];
    s.read_exact(&mut echoed).await.unwrap();
    assert_eq!(e.state.live_connections(), 1);

    KeyStore::open(&e.db).unwrap().revoke("Cyrille").unwrap();
    let start = std::time::Instant::now();
    assert!(read_until_closed(&mut s).await.is_empty());
    assert!(start.elapsed() < Duration::from_secs(1), "took {:?}", start.elapsed());

    // handles are released
    for _ in 0..50 {
        if e.state.live_connections() == 0 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("registry leaked a handle");
}

#[tokio::test]
async fn nick_case_variant_disconnects() {
    let e = env(Duration::from_secs(5)).await;
    let (mut s, code) = e.enter(&e.ticket("Cyrille", "b1")).await;
    assert_eq!(code, 0);
    let mut sent = intention(2);
    sent.extend(hello("cyrille"));
    s.write_all(&sent).await.unwrap();
    let got = read_until_closed(&mut s).await;
    assert_eq!(got, mc::login_disconnect("Ник не совпадает с ключом"));
    assert_eq!(e.upstream_conns.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn ticket_nick_lookup_ignores_case_but_hello_must_match_stored() {
    let mut e = env(Duration::from_secs(5)).await;
    // ticket carries a case variant; the stored nick is "Cyrille"
    let (mut s, code) = e.enter(&e.ticket("CYRILLE", "b1")).await;
    assert_eq!(code, 0);
    let mut sent = intention(2);
    sent.extend(hello("Cyrille"));
    s.write_all(&sent).await.unwrap();
    assert_eq!(e.upstream_bytes(sent.len()).await, sent);
}

#[tokio::test]
async fn split_writes_still_pass() {
    let mut e = env(Duration::from_secs(5)).await;
    let (mut s, code) = e.enter(&e.ticket("Cyrille", "b1")).await;
    assert_eq!(code, 0);
    let mut sent = intention(2);
    sent.extend(hello("Cyrille"));
    for piece in sent.chunks(3) {
        s.write_all(piece).await.unwrap();
        s.flush().await.unwrap();
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(e.upstream_bytes(sent.len()).await, sent);
}

#[tokio::test]
async fn prelogin_over_8k_closes() {
    let e = env(Duration::from_secs(5)).await;
    let (mut s, code) = e.enter(&e.ticket("Cyrille", "b1")).await;
    assert_eq!(code, 0);
    // Intention padded to the 4096-byte frame limit (the parser ignores trailing bytes), then
    // a second frame that never completes: 4099 + 2 + 4094 bytes is more than 8 KiB.
    let mut body = intention(2)[1..].to_vec();
    body.resize(4096, 0);
    let mut sent = vec![0x80, 0x20];
    sent.extend(body);
    sent.extend([0x80, 0x20]);
    sent.extend(vec![0u8; 4094]);
    s.write_all(&sent).await.unwrap();
    assert!(read_until_closed(&mut s).await.is_empty());
    assert_eq!(e.upstream_conns.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn backdated_revocation_is_still_seen() {
    let e = env(Duration::from_millis(100)).await;
    let (mut s, code) = e.enter(&e.ticket("Cyrille", "b1")).await;
    assert_eq!(code, 0);
    let mut sent = intention(2);
    sent.extend(hello("Cyrille"));
    s.write_all(&sent).await.unwrap();
    let mut echoed = vec![0u8; sent.len()];
    s.read_exact(&mut echoed).await.unwrap();

    // let the watcher run a few polls, then commit a revocation stamped a few seconds ago
    tokio::time::sleep(Duration::from_millis(500)).await;
    let conn = rusqlite::Connection::open(&e.db).unwrap();
    conn.busy_timeout(Duration::from_secs(5)).unwrap();
    conn.execute("UPDATE keys SET revoked = ?1 WHERE nick = 'Cyrille'", [now_secs() - 4]).unwrap();
    let start = std::time::Instant::now();
    assert!(read_until_closed(&mut s).await.is_empty());
    assert!(start.elapsed() < Duration::from_secs(1), "took {:?}", start.elapsed());
}

use axum::Router;
use axum::http::StatusCode;
use axum::routing::{get, post};
use dist_format::report_token::ReportToken;
use dist_format::api::{
    ApiError as WireError, ApiErrorCode, LauncherInfo, MANIFEST_LIMIT, ManifestLink, SessionRequest,
    SessionResponse, TicketRequest, TicketResponse,
};
use dist_format::{
    FileEntry, GateAddr, Gates, LauncherRelease, Manifest, OwnerKey, PackEntry, Platform,
    ReleaseFile, Signed, sha256_hex, sign,
};
use ed25519_dalek::SigningKey;
use launcher::DataDirs;
use launcher::api::{ApiError, GateClient};
use launcher::baked::Baked;
use launcher::pin;
use launcher::update::HttpFetcher;
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio_rustls::TlsAcceptor;
use tokio_rustls::server::TlsStream;

// ---------- TLS test server ----------

struct TlsListener {
    rx: mpsc::Receiver<(TlsStream<TcpStream>, SocketAddr)>,
    local: SocketAddr,
}

impl axum::serve::Listener for TlsListener {
    type Io = TlsStream<TcpStream>;
    type Addr = SocketAddr;
    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        self.rx.recv().await.expect("acceptor task alive")
    }
    fn local_addr(&self) -> std::io::Result<Self::Addr> {
        Ok(self.local)
    }
}

struct TestGate {
    addr: GateAddr,
    hits: Arc<AtomicUsize>,
}

fn new_cert() -> (rustls::pki_types::CertificateDer<'static>, Vec<u8>) {
    let ck = rcgen::generate_simple_self_signed(vec!["kubache-gate".to_string()]).unwrap();
    (ck.cert.der().clone(), ck.signing_key.serialize_der())
}

async fn serve_tls(app: Router) -> (SocketAddr, String) {
    let (cert, key) = new_cert();
    let sha = sha256_hex(cert.as_ref());
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    #[allow(deprecated)]
    let cfg = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![cert],
            rustls::pki_types::PrivateKeyDer::try_from(key).unwrap(),
        )
        .unwrap();
    let acceptor = TlsAcceptor::from(Arc::new(cfg));
    let tcp = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let local = tcp.local_addr().unwrap();
    let (tx, rx) = mpsc::channel(16);
    tokio::spawn(async move {
        loop {
            let Ok((s, peer)) = tcp.accept().await else { continue };
            let (acc, tx) = (acceptor.clone(), tx.clone());
            tokio::spawn(async move {
                if let Ok(t) = acc.accept(s).await {
                    let _ = tx.send((t, peer)).await;
                }
            });
        }
    });
    tokio::spawn(async move {
        axum::serve(TlsListener { rx, local }, app).await.unwrap();
    });
    (local, sha)
}

/// A gate answering /v1/session and /v1/ticket with fixed (status, body).
async fn gate(session: (u16, String), ticket: (u16, String)) -> TestGate {
    let hits = Arc::new(AtomicUsize::new(0));
    let (h1, h2) = (hits.clone(), hits.clone());
    let reply = |(code, body): (u16, String)| {
        (StatusCode::from_u16(code).unwrap(), [("content-type", "application/json")], body)
    };
    let (s, t) = (session, ticket);
    let app = Router::new()
        .route(
            "/v1/session",
            post(move || {
                h1.fetch_add(1, Ordering::SeqCst);
                let r = reply(s.clone());
                async move { r }
            }),
        )
        .route(
            "/v1/ticket",
            post(move || {
                h2.fetch_add(1, Ordering::SeqCst);
                let r = reply(t.clone());
                async move { r }
            }),
        );
    let (local, sha) = serve_tls(app).await;
    TestGate {
        addr: GateAddr {
            api: local.to_string(),
            game: format!("{}:{}", local.ip(), local.port() + 1),
            cert_sha256: sha,
        },
        hits,
    }
}

/// Plain-HTTP server for the `gates_url` document.
async fn serve_gates_url(body: Vec<u8>) -> String {
    serve_gates_url_counted(body).await.0
}

async fn serve_gates_url_counted(body: Vec<u8>) -> (String, Arc<AtomicUsize>) {
    let hits = Arc::new(AtomicUsize::new(0));
    let h = hits.clone();
    let app = Router::new().route(
        "/gates.json",
        get(move || {
            h.fetch_add(1, Ordering::SeqCst);
            let b = body.clone();
            async move { b }
        }),
    );
    let tcp = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = tcp.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(tcp, app).await.unwrap() });
    (format!("http://127.0.0.1:{port}/gates.json"), hits)
}

/// Accepts TCP connections and holds them without ever answering.
async fn hanging_addr() -> (GateAddr, Arc<AtomicUsize>) {
    let tcp = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = tcp.local_addr().unwrap().port();
    let accepted = Arc::new(AtomicUsize::new(0));
    let a = accepted.clone();
    tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((s, _)) = tcp.accept().await {
            a.fetch_add(1, Ordering::SeqCst);
            held.push(s);
        }
    });
    let addr = GateAddr {
        api: format!("127.0.0.1:{port}"),
        game: format!("127.0.0.1:{}", port + 1),
        cert_sha256: sha256_hex(b"hang"),
    };
    (addr, accepted)
}

async fn dead_addr() -> GateAddr {
    let tcp = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = tcp.local_addr().unwrap().port();
    drop(tcp);
    GateAddr {
        api: format!("127.0.0.1:{port}"),
        game: format!("127.0.0.1:{}", port + 1),
        cert_sha256: sha256_hex(b"nobody"),
    }
}

// ---------- fixtures ----------

fn owner() -> SigningKey {
    SigningKey::from_bytes(&[7u8; 32])
}

fn other() -> SigningKey {
    SigningKey::from_bytes(&[9u8; 32])
}

fn owner_keys() -> Vec<OwnerKey> {
    vec![OwnerKey { id: "o1".into(), key: owner().verifying_key() }]
}

const PLATFORM: Platform = Platform::WindowsX64;

fn pack_id() -> String {
    sha256_hex(b"pack-a")
}

fn manifest(build: &str, platform: Platform) -> Manifest {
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
            pack: pack_id(),
        }],
        packs: vec![PackEntry { id: pack_id(), size: 10 }],
    }
}

fn release() -> LauncherRelease {
    let mut files = BTreeMap::new();
    files.insert(
        PLATFORM,
        ReleaseFile { key: "launcher/0.2.0/win.exe".into(), sha256: sha256_hex(b"l"), size: 5 },
    );
    LauncherRelease { format: 1, latest: "0.2.0".into(), min: "0.1.0".into(), files }
}

/// The signed manifest object as the bucket holds it.
fn object(signer: &SigningKey, m: &Manifest) -> Vec<u8> {
    serde_json::to_vec(&sign(m, signer, "o1")).unwrap()
}

/// Plain-HTTP "bucket" serving one object at a presigned-looking URL; counts downloads.
struct Bucket {
    url: String,
    hits: Arc<AtomicUsize>,
}

async fn bucket(body: Vec<u8>) -> Bucket {
    let hits = Arc::new(AtomicUsize::new(0));
    let h = hits.clone();
    let app = Router::new().route(
        "/builds/m.json",
        get(move || {
            h.fetch_add(1, Ordering::SeqCst);
            let b = body.clone();
            async move { b }
        }),
    );
    let tcp = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = tcp.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(tcp, app).await.unwrap() });
    Bucket { url: format!("http://127.0.0.1:{port}/builds/m.json?X-Amz-Signature=MANIFESTSECRET"), hits }
}

/// A link that describes `body` truthfully.
fn link_to(url: &str, body: &[u8]) -> ManifestLink {
    ManifestLink { url: url.into(), size: body.len() as u64, sha256: sha256_hex(body) }
}

fn session_body(build: &str, link: ManifestLink, packs: &[(&str, &str)], launcher: Option<LauncherInfo>) -> String {
    let resp = SessionResponse {
        nick: "Tester".into(),
        build: build.into(),
        manifest: link,
        packs: packs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
        launcher,
        report_token: Some(ReportToken("body.sig".into())),
    };
    serde_json::to_string(&resp).unwrap()
}

/// Session JSON for `m` signed by `signer`, with the manifest served by a fresh bucket.
async fn session_json(
    signer: &SigningKey,
    m: &Manifest,
    build: &str,
    packs: &[(&str, &str)],
    launcher: Option<LauncherInfo>,
) -> String {
    session_served(signer, m, build, packs, launcher).await.0
}

async fn session_served(
    signer: &SigningKey,
    m: &Manifest,
    build: &str,
    packs: &[(&str, &str)],
    launcher: Option<LauncherInfo>,
) -> (String, Bucket) {
    let body = object(signer, m);
    let b = bucket(body.clone()).await;
    (session_body(build, link_to(&b.url, &body), packs, launcher), b)
}

async fn good_session() -> (u16, String) {
    let m = manifest("b1", PLATFORM);
    (200, session_json(&owner(), &m, "b1", &[(&pack_id(), "https://s3.example/p?sig=SECRET")], None).await)
}

/// Downloads without retry pauses.
fn fetcher() -> HttpFetcher {
    HttpFetcher::with_delays(vec![]).unwrap()
}

fn ticket_ok() -> (u16, String) {
    (200, serde_json::to_string(&TicketResponse { ticket: "tkt-123".into() }).unwrap())
}

fn err_body(code: ApiErrorCode, retry: Option<u64>) -> String {
    serde_json::to_string(&WireError { error: code, retry_after: retry }).unwrap()
}

fn session_req() -> SessionRequest {
    SessionRequest {
        key: "kb1-TESTERKEYSECRET".into(),
        launcher_version: "0.1.0".into(),
        platform: PLATFORM.as_str().into(),
        installed_build: None,
    }
}

fn ticket_req() -> TicketRequest {
    TicketRequest {
        key: "kb1-TESTERKEYSECRET".into(),
        platform: PLATFORM.as_str().into(),
        installed_build: "b1".into(),
    }
}

fn setup(gates: Vec<GateAddr>, gates_url: &str) -> (tempfile::TempDir, DataDirs, Baked) {
    let tmp = tempfile::tempdir().unwrap();
    let dirs = DataDirs::at(&tmp.path().join("Kubache"));
    std::fs::create_dir_all(&dirs.root).unwrap();
    let baked = Baked { gates_url: gates_url.into(), owner_keys: owner_keys(), gates };
    (tmp, dirs, baked)
}

fn signed_gates(signer: &SigningKey, gates: Vec<GateAddr>) -> Vec<u8> {
    serde_json::to_vec(&sign(&Gates { format: 1, gates }, signer, "o1")).unwrap()
}

// ---------- tests ----------

#[tokio::test]
async fn pinned_cert_accepted() {
    let g = gate(good_session().await, ticket_ok()).await;
    let (_t, dirs, baked) = setup(vec![g.addr.clone()], "");
    let c = GateClient::connect(&baked, &dirs);
    let s = c.session(session_req(), &fetcher()).await.unwrap();
    assert_eq!(s.nick, "Tester");
    assert_eq!(s.build, "b1");
    assert_eq!(s.manifest.platform, PLATFORM);
    assert_eq!(s.packs.get(&pack_id()).map(String::as_str), Some("https://s3.example/p?sig=SECRET"));
    assert!(s.launcher.is_none());
    assert_eq!(s.report_token, Some(ReportToken("body.sig".into())));
    assert_eq!(c.ticket(ticket_req()).await.unwrap(), "tkt-123");
    let (host, sha) = c.game_addr();
    assert_eq!(host, g.addr.game);
    assert_eq!(sha, g.addr.cert_sha256);
}

#[tokio::test]
async fn other_cert_rejected() {
    let real = gate(good_session().await, ticket_ok()).await;
    let imposter = gate(good_session().await, ticket_ok()).await;
    // First gate's address answers with a different certificate than the pinned one.
    let bad = GateAddr { cert_sha256: real.addr.cert_sha256.clone(), ..imposter.addr.clone() };
    let (_t, dirs, baked) = setup(vec![bad.clone()], "");
    let c = GateClient::connect(&baked, &dirs);
    assert!(matches!(c.session(session_req(), &fetcher()).await, Err(ApiError::Unreachable)));
    assert_eq!(imposter.hits.load(Ordering::SeqCst), 0, "no HTTP request through a bad cert");

    // With a second, correctly pinned gate the client moves on to it.
    let (_t, dirs, baked) = setup(vec![bad, real.addr.clone()], "");
    let c = GateClient::connect(&baked, &dirs);
    c.session(session_req(), &fetcher()).await.unwrap();
    assert_eq!(real.hits.load(Ordering::SeqCst), 1);
    assert_eq!(c.game_addr().1, real.addr.cert_sha256);
}

#[tokio::test]
async fn malformed_pin_rejects_everything() {
    let g = gate(good_session().await, ticket_ok()).await;
    let connect = |pin: &str| {
        let cfg = pin::client_config(pin);
        let addr = g.addr.api.clone();
        async move {
            let tcp = TcpStream::connect(addr).await.unwrap();
            let name = rustls::pki_types::ServerName::try_from("kubache-gate").unwrap();
            tokio_rustls::TlsConnector::from(cfg).connect(name, tcp).await.map(|_| ())
        }
    };
    // Sanity: the right pin (upper-case, padded) handshakes; malformed ones do not.
    let padded = format!(" {} ", g.addr.cert_sha256.to_uppercase());
    connect(&padded).await.unwrap();
    for bad in ["abc", "", "not hex", &"z".repeat(64), &g.addr.cert_sha256[..63]] {
        assert!(connect(bad).await.is_err(), "pin {bad:?} must fail the handshake");
    }
    // And through the client.
    let bad = GateAddr { cert_sha256: "abc".into(), ..g.addr.clone() };
    let (_t, dirs, baked) = setup(vec![bad], "");
    let c = GateClient::connect(&baked, &dirs);
    assert!(matches!(c.session(session_req(), &fetcher()).await, Err(ApiError::Unreachable)));
}

#[tokio::test]
async fn working_gate_goes_first_after_fallback() {
    let live = gate(good_session().await, ticket_ok()).await;
    let (hang, hang_conns) = hanging_addr().await;
    let (url, doc_hits) = serve_gates_url_counted(signed_gates(&owner(), vec![live.addr.clone()])).await;
    let (_t, dirs, baked) = setup(vec![hang], &url);
    let c = GateClient::connect(&baked, &dirs)
        .with_timeouts(std::time::Duration::from_millis(500), std::time::Duration::from_millis(800));
    assert_eq!(c.ticket(ticket_req()).await.unwrap(), "tkt-123");
    assert_eq!((hang_conns.load(Ordering::SeqCst), doc_hits.load(Ordering::SeqCst)), (1, 1));

    let started = std::time::Instant::now();
    assert_eq!(c.ticket(ticket_req()).await.unwrap(), "tkt-123");
    assert!(started.elapsed() < std::time::Duration::from_millis(400));
    assert_eq!((hang_conns.load(Ordering::SeqCst), doc_hits.load(Ordering::SeqCst)), (1, 1));
    assert_eq!(live.hits.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn cache_replaced_when_another_gate_answers() {
    let live = gate(good_session().await, ticket_ok()).await;
    let stale = dead_addr().await;
    let (_t, dirs, baked) = setup(vec![live.addr.clone()], "");
    std::fs::write(&dirs.gate_cache_file, serde_json::to_vec(&stale).unwrap()).unwrap();
    let c = GateClient::connect(&baked, &dirs);
    c.session(session_req(), &fetcher()).await.unwrap();
    let cached: GateAddr =
        serde_json::from_slice(&std::fs::read(&dirs.gate_cache_file).unwrap()).unwrap();
    assert_eq!(cached, live.addr);
}

#[tokio::test]
async fn cache_not_written_on_errors() {
    let url_gate = gate((401, err_body(ApiErrorCode::UnknownKey, None)), ticket_ok()).await;
    let (_t, dirs, baked) = setup(vec![], "");
    let url = serve_gates_url(signed_gates(&owner(), vec![url_gate.addr.clone()])).await;
    let baked = Baked { gates_url: url, ..baked };
    let c = GateClient::connect(&baked, &dirs);
    assert!(matches!(c.session(session_req(), &fetcher()).await, Err(ApiError::UnknownKey)));
    assert!(!dirs.gate_cache_file.exists());

    // A forged manifest is no success either.
    let m = manifest("b1", PLATFORM);
    let forged = session_json(&other(), &m, "b1", &[(&pack_id(), "https://x/p")], None).await;
    let g = gate((200, forged), ticket_ok()).await;
    let (_t, dirs, baked) = setup(vec![g.addr.clone()], "");
    let c = GateClient::connect(&baked, &dirs);
    assert!(c.session(session_req(), &fetcher()).await.is_err());
    assert!(!dirs.gate_cache_file.exists());
}

#[tokio::test]
async fn gates_url_redirect_not_followed() {
    let live = gate(good_session().await, ticket_ok()).await;
    let target = serve_gates_url(signed_gates(&owner(), vec![live.addr.clone()])).await;
    let t = target.clone();
    let app = Router::new().route(
        "/gates.json",
        get(move || {
            let t = t.clone();
            async move { axum::response::Redirect::temporary(&t) }
        }),
    );
    let tcp = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = tcp.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(tcp, app).await.unwrap() });
    let (_t, dirs, baked) = setup(vec![dead_addr().await], &format!("http://127.0.0.1:{port}/gates.json"));
    let c = GateClient::connect(&baked, &dirs);
    assert!(matches!(c.session(session_req(), &fetcher()).await, Err(ApiError::Unreachable)));
}

#[tokio::test]
async fn plain_http_gates_url_refused_off_localhost() {
    let live = gate(good_session().await, ticket_ok()).await;
    // Not a local address: https_only must reject before any connection is made.
    let (_t, dirs, baked) = setup(vec![dead_addr().await], "http://example.invalid/gates.json");
    let c = GateClient::connect(&baked, &dirs);
    assert!(matches!(c.session(session_req(), &fetcher()).await, Err(ApiError::Unreachable)));
    assert_eq!(live.hits.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn release_format_checked() {
    let m = manifest("b1", PLATFORM);
    let mut rel = release();
    rel.format = 2;
    let info = LauncherInfo { release: sign(&rel, &owner(), "o1"), url: "https://x/l".into() };
    let g = gate((200, session_json(&owner(), &m, "b1", &[(&pack_id()[..], "https://x/p")], Some(info)).await), ticket_ok()).await;
    let (_t, dirs, baked) = setup(vec![g.addr.clone()], "");
    let r = GateClient::connect(&baked, &dirs).session(session_req(), &fetcher()).await;
    assert!(matches!(r, Err(ApiError::Protocol(_))));
}

#[tokio::test]
async fn fallback_to_gates_json() {
    let live = gate(good_session().await, ticket_ok()).await;
    let url = serve_gates_url(signed_gates(&owner(), vec![live.addr.clone()])).await;
    let (_t, dirs, baked) = setup(vec![dead_addr().await], &url);
    let c = GateClient::connect(&baked, &dirs);
    c.session(session_req(), &fetcher()).await.unwrap();
    assert!(dirs.gate_cache_file.exists());
    assert_eq!(c.game_addr().0, live.addr.game);

    // Next start uses the cache first, without gates_url.
    let (_t2, _d2, baked2) = setup(vec![dead_addr().await], "http://127.0.0.1:1/none");
    let c2 = GateClient::connect(&baked2, &dirs);
    c2.session(session_req(), &fetcher()).await.unwrap();
    assert_eq!(live.hits.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn only_answering_gate_is_cached() {
    let live = gate(good_session().await, ticket_ok()).await;
    let dead = dead_addr().await;
    let url = serve_gates_url(signed_gates(&owner(), vec![dead.clone(), live.addr.clone()])).await;
    let (_t, dirs, baked) = setup(vec![], &url);
    let c = GateClient::connect(&baked, &dirs);
    c.session(session_req(), &fetcher()).await.unwrap();
    // Compare the cached gate as a whole, not by substring: Windows hands out ephemeral ports in
    // sequence, so the dead gate's api port is often the live gate's port + 1, which is the live
    // gate's (unbound) game port, and a `contains` check on the file then fails.
    let cached: GateAddr = serde_json::from_slice(&std::fs::read(&dirs.gate_cache_file).unwrap()).unwrap();
    assert_eq!(cached, live.addr, "cached {cached:?}; dead gate {dead:?}");
    assert_ne!(cached.api, dead.api);
}

#[tokio::test]
async fn unsigned_gates_json_ignored() {
    let live = gate(good_session().await, ticket_ok()).await;
    // Signed by a stranger.
    let url = serve_gates_url(signed_gates(&other(), vec![live.addr.clone()])).await;
    let (_t, dirs, baked) = setup(vec![dead_addr().await], &url);
    let c = GateClient::connect(&baked, &dirs);
    assert!(matches!(c.session(session_req(), &fetcher()).await, Err(ApiError::Unreachable)));
    assert!(!dirs.gate_cache_file.exists());
    assert_eq!(live.hits.load(Ordering::SeqCst), 0);

    // Plain, unsigned Gates JSON.
    let plain = serde_json::to_vec(&Gates { format: 1, gates: vec![live.addr.clone()] }).unwrap();
    let url = serve_gates_url(plain).await;
    let (_t, dirs, baked) = setup(vec![dead_addr().await], &url);
    let c = GateClient::connect(&baked, &dirs);
    assert!(matches!(c.session(session_req(), &fetcher()).await, Err(ApiError::Unreachable)));
    assert_eq!(live.hits.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn oversized_gates_json_ignored() {
    let live = gate(good_session().await, ticket_ok()).await;
    let mut body = signed_gates(&owner(), vec![live.addr.clone()]);
    body.extend(std::iter::repeat(b' ').take(100 * 1024));
    let url = serve_gates_url(body).await;
    let (_t, dirs, baked) = setup(vec![dead_addr().await], &url);
    let c = GateClient::connect(&baked, &dirs);
    assert!(matches!(c.session(session_req(), &fetcher()).await, Err(ApiError::Unreachable)));
}

#[tokio::test]
async fn corrupt_gate_cache_ignored() {
    let g = gate(good_session().await, ticket_ok()).await;
    let (_t, dirs, baked) = setup(vec![g.addr.clone()], "");
    std::fs::write(&dirs.gate_cache_file, b"{ not json \xff\xfe").unwrap();
    let c = GateClient::connect(&baked, &dirs);
    c.session(session_req(), &fetcher()).await.unwrap();
}

#[tokio::test]
async fn error_codes_mapped() {
    let cases: Vec<(u16, ApiErrorCode, Option<u64>)> = vec![
        (401, ApiErrorCode::UnknownKey, None),
        (403, ApiErrorCode::Revoked, None),
        (409, ApiErrorCode::OutdatedBuild, None),
        (429, ApiErrorCode::RateLimited, Some(42)),
        (503, ApiErrorCode::NoBuild, None),
    ];
    for (status, code, retry) in cases {
        let body = err_body(code, retry);
        let g = gate((status, body.clone()), (status, body)).await;
        let (_t, dirs, baked) = setup(vec![g.addr.clone()], "");
        let c = GateClient::connect(&baked, &dirs);
        let e1 = c.session(session_req(), &fetcher()).await.unwrap_err();
        let e2 = c.ticket(ticket_req()).await.unwrap_err();
        for e in [e1, e2] {
            match (status, e) {
                (401, ApiError::UnknownKey)
                | (403, ApiError::Revoked)
                | (409, ApiError::OutdatedBuild)
                | (503, ApiError::NoBuild) => {}
                (429, ApiError::RateLimited(42)) => {}
                (s, e) => panic!("status {s} mapped to {e:?}"),
            }
        }
    }
}

#[tokio::test]
async fn bad_request_unknown_status_and_garbage_are_protocol() {
    for (status, body) in [
        (400, err_body(ApiErrorCode::BadRequest, None)),
        (418, err_body(ApiErrorCode::UnknownKey, None)),
        (401, "<html>nope</html>".to_string()),
        (200, "not json".to_string()),
    ] {
        let g = gate((status, body.clone()), (status, body)).await;
        let (_t, dirs, baked) = setup(vec![g.addr.clone()], "");
        let c = GateClient::connect(&baked, &dirs);
        assert!(matches!(c.session(session_req(), &fetcher()).await, Err(ApiError::Protocol(_))), "{status}");
    }
}

#[tokio::test]
async fn http_error_does_not_fall_back() {
    let first = gate((401, err_body(ApiErrorCode::UnknownKey, None)), ticket_ok()).await;
    let second = gate(good_session().await, ticket_ok()).await;
    let (_t, dirs, baked) = setup(vec![first.addr.clone(), second.addr.clone()], "");
    let c = GateClient::connect(&baked, &dirs);
    assert!(matches!(c.session(session_req(), &fetcher()).await, Err(ApiError::UnknownKey)));
    assert_eq!(first.hits.load(Ordering::SeqCst), 1);
    assert_eq!(second.hits.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn manifest_signature_checked() {
    let m = manifest("b1", PLATFORM);
    let forged = session_json(&other(), &m, "b1", &[(&pack_id(), "https://x/p")], None).await;
    let g = gate((200, forged), ticket_ok()).await;
    let (_t, dirs, baked) = setup(vec![g.addr.clone()], "");
    let c = GateClient::connect(&baked, &dirs);
    assert!(matches!(c.session(session_req(), &fetcher()).await, Err(ApiError::Protocol(_))));
}

#[tokio::test]
async fn session_content_checks() {
    let url = [(&pack_id()[..], "https://x/p")];
    let ok_m = manifest("b1", PLATFORM);
    let mut bad_m = manifest("b1", PLATFORM);
    bad_m.launch = "missing".into(); // fails validate()
    let cases = vec![
        // manifest for another platform
        session_json(&owner(), &manifest("b1", Platform::MacosArm64), "b1", &url, None).await,
        // build differs from the manifest's
        session_json(&owner(), &ok_m, "b2", &url, None).await,
        // invalid manifest, properly signed
        session_json(&owner(), &bad_m, "b1", &url, None).await,
        // missing pack url
        session_json(&owner(), &ok_m, "b1", &[], None).await,
    ];
    for body in cases {
        let g = gate((200, body), ticket_ok()).await;
        let (_t, dirs, baked) = setup(vec![g.addr.clone()], "");
        let c = GateClient::connect(&baked, &dirs);
        assert!(matches!(c.session(session_req(), &fetcher()).await, Err(ApiError::Protocol(_))));
    }
}

#[tokio::test]
async fn launcher_release_verified() {
    let m = manifest("b1", PLATFORM);
    let url = [(&pack_id()[..], "https://x/p")];
    let good = LauncherInfo { release: sign(&release(), &owner(), "o1"), url: "https://x/l".into() };
    let forged = LauncherInfo { release: sign(&release(), &other(), "o1"), url: "https://x/l".into() };
    let mut no_file = release();
    no_file.files.clear();
    let missing = LauncherInfo { release: sign(&no_file, &owner(), "o1"), url: "https://x/l".into() };

    let g = gate((200, session_json(&owner(), &m, "b1", &url, Some(good)).await), ticket_ok()).await;
    let (_t, dirs, baked) = setup(vec![g.addr.clone()], "");
    let s = GateClient::connect(&baked, &dirs).session(session_req(), &fetcher()).await.unwrap();
    let (rel, u) = s.launcher.unwrap();
    assert_eq!(rel.latest, "0.2.0");
    assert_eq!(u, "https://x/l");

    for bad in [forged, missing] {
        let g = gate((200, session_json(&owner(), &m, "b1", &url, Some(bad)).await), ticket_ok()).await;
        let (_t, dirs, baked) = setup(vec![g.addr.clone()], "");
        let r = GateClient::connect(&baked, &dirs).session(session_req(), &fetcher()).await;
        assert!(matches!(r, Err(ApiError::Protocol(_))));
    }
}

#[tokio::test]
async fn errors_do_not_leak_secrets() {
    let g = gate((200, "garbage".into()), ticket_ok()).await;
    let (_t, dirs, baked) = setup(vec![g.addr.clone()], "");
    let c = GateClient::connect(&baked, &dirs);
    let e = format!("{:?} {}", c.session(session_req(), &fetcher()).await.unwrap_err(), "x");
    assert!(!e.contains("TESTERKEYSECRET"));
}

// ---------- manifest by link ----------

/// A gate whose `/v1/session` answers the given bodies in turn (the last one repeats).
async fn gate_seq(bodies: Vec<String>) -> TestGate {
    let hits = Arc::new(AtomicUsize::new(0));
    let h = hits.clone();
    let app = Router::new().route(
        "/v1/session",
        post(move || {
            let i = h.fetch_add(1, Ordering::SeqCst);
            let body = bodies[i.min(bodies.len() - 1)].clone();
            async move { (StatusCode::OK, [("content-type", "application/json")], body) }
        }),
    );
    let (local, sha) = serve_tls(app).await;
    TestGate {
        addr: GateAddr {
            api: local.to_string(),
            game: format!("{}:{}", local.ip(), local.port() + 1),
            cert_sha256: sha,
        },
        hits,
    }
}

fn big_manifest(build: &str, files: usize) -> Manifest {
    let mut m = manifest(build, PLATFORM);
    m.files = (0..files)
        .map(|i| FileEntry {
            path: format!("home/data/f{i:05}.bin"),
            size: 1,
            sha256: sha256_hex(format!("{i}").as_bytes()),
            exec: false,
            pack: pack_id(),
        })
        .collect();
    m.launch = "home/data/f00000.bin".into();
    m
}

#[tokio::test]
async fn manifest_fetched_from_link_and_verified() {
    let m = big_manifest("b1", 5_000);
    let (body, b) = session_served(&owner(), &m, "b1", &[(&pack_id(), "https://x/p")], None).await;
    assert!(body.len() < 2048, "session answer is {} bytes", body.len());
    assert!(!body.contains("payload") && !body.contains("home/data"), "no inline manifest");
    let g = gate((200, body), ticket_ok()).await;
    let (_t, dirs, baked) = setup(vec![g.addr.clone()], "");
    let c = GateClient::connect(&baked, &dirs);
    let s = c.session(session_req(), &fetcher()).await.unwrap();
    assert_eq!(*s.manifest, m);
    assert_eq!(s.manifest_sha256, sha256_hex(&object(&owner(), &m)));
    assert_eq!(b.hits.load(Ordering::SeqCst), 1);
    assert!(dirs.gate_cache_file.exists(), "a verified session is a success");
    // The download leaves nothing behind in the data directory.
    let mut left: Vec<String> = std::fs::read_dir(&dirs.root)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    left.sort();
    assert_eq!(left, ["gates.json"]);
}

type MakeLink = Box<dyn Fn(&str, &[u8]) -> ManifestLink>;

#[tokio::test]
async fn tampered_or_foreign_manifest_at_link_rejected() {
    let packs = [(&pack_id()[..], "https://x/p")];
    let good = object(&owner(), &manifest("b1", PLATFORM));
    let mut tampered: Signed = sign(&manifest("b1", PLATFORM), &owner(), "o1");
    let mut evil = manifest("b1", PLATFORM);
    evil.files[0].sha256 = sha256_hex(b"evil");
    tampered.payload = sign(&evil, &owner(), "o1").payload;
    let mut invalid = manifest("b1", PLATFORM);
    invalid.launch = "missing".into();

    // Bytes served at the link. The link describes them truthfully, so only the content
    // checks can catch them.
    let bodies: Vec<Vec<u8>> = vec![
        object(&other(), &manifest("b1", PLATFORM)),
        serde_json::to_vec(&tampered).unwrap(),
        object(&owner(), &manifest("b2", PLATFORM)),
        object(&owner(), &manifest("b1", Platform::MacosArm64)),
        object(&owner(), &invalid),
        serde_json::to_vec(&manifest("b1", PLATFORM)).unwrap(),
        b"garbage".to_vec(),
    ];
    let mut cases: Vec<(Vec<u8>, MakeLink)> =
        bodies.into_iter().map(|b| (b, Box::new(|u: &str, b: &[u8]| link_to(u, b)) as MakeLink)).collect();
    // The right bytes, but the link announces another hash or size.
    cases.push((good.clone(), Box::new(|u, b| ManifestLink { sha256: sha256_hex(b"x"), ..link_to(u, b) })));
    cases.push((good.clone(), Box::new(|u, b| ManifestLink { size: b.len() as u64 + 1, ..link_to(u, b) })));
    cases.push((good.clone(), Box::new(|u, b| ManifestLink { size: b.len() as u64 - 1, ..link_to(u, b) })));

    for (i, (bytes, mk)) in cases.into_iter().enumerate() {
        let b = bucket(bytes.clone()).await;
        let body = session_body("b1", mk(&b.url, &bytes), &packs, None);
        let g = gate((200, body), ticket_ok()).await;
        let (_t, dirs, baked) = setup(vec![g.addr.clone()], "");
        let c = GateClient::connect(&baked, &dirs);
        let r = c.session(session_req(), &fetcher()).await;
        assert!(matches!(r, Err(ApiError::Protocol(_))), "case {i}: {r:?}");
        assert!(!dirs.gate_cache_file.exists(), "case {i}: not a success");
    }
}

#[tokio::test]
async fn oversize_manifest_rejected() {
    let packs = [(&pack_id()[..], "https://x/p")];
    // Announced over the limit: refused before any download.
    let b = bucket(object(&owner(), &manifest("b1", PLATFORM))).await;
    let link = ManifestLink { url: b.url.clone(), size: MANIFEST_LIMIT + 1, sha256: sha256_hex(b"x") };
    let g = gate((200, session_body("b1", link, &packs, None)), ticket_ok()).await;
    let (_t, dirs, baked) = setup(vec![g.addr.clone()], "");
    let r = GateClient::connect(&baked, &dirs).session(session_req(), &fetcher()).await;
    assert!(matches!(r, Err(ApiError::Protocol(_))), "{r:?}");
    assert_eq!(b.hits.load(Ordering::SeqCst), 0);

    // Announced small, served big: the download stops at the announced size, no retry.
    let mut big = object(&owner(), &manifest("b1", PLATFORM));
    let announced = link_to("", &big);
    big.resize(8 * 1024 * 1024, b' ');
    let b = bucket(big).await;
    let link = ManifestLink { url: b.url.clone(), ..announced };
    let g = gate((200, session_body("b1", link, &packs, None)), ticket_ok()).await;
    let (_t, dirs, baked) = setup(vec![g.addr.clone()], "");
    let c = GateClient::connect(&baked, &dirs);
    let r = c.session(session_req(), &HttpFetcher::with_delays(vec![std::time::Duration::ZERO; 3]).unwrap()).await;
    assert!(matches!(r, Err(ApiError::Protocol(_))), "{r:?}");
    assert_eq!(b.hits.load(Ordering::SeqCst), 1, "not retried");
}

/// The link-refresh path asks for a new session: same build, new link. The verified manifest
/// already held is used again; a new build is downloaded.
#[tokio::test]
async fn same_build_manifest_not_downloaded_again() {
    let packs = [(&pack_id()[..], "https://x/p")];
    let m1 = manifest("b1", PLATFORM);
    let (first, b1) = session_served(&owner(), &m1, "b1", &packs, None).await;
    // A fresh presigned link to the same object, as the gate gives on every session.
    let (again, b1_again) = session_served(&owner(), &m1, "b1", &packs, None).await;
    let (newer, b2) = session_served(&owner(), &manifest("b2", PLATFORM), "b2", &packs, None).await;
    let g = gate_seq(vec![first, again, newer]).await;
    let (_t, dirs, baked) = setup(vec![g.addr.clone()], "");
    let c = GateClient::connect(&baked, &dirs);

    let s1 = c.session(session_req(), &fetcher()).await.unwrap();
    let s2 = c.session(session_req(), &fetcher()).await.unwrap();
    assert_eq!(s2.build, "b1");
    assert_eq!(s2.manifest, s1.manifest);
    assert_eq!(s2.manifest_sha256, s1.manifest_sha256);
    assert_eq!((b1.hits.load(Ordering::SeqCst), b1_again.hits.load(Ordering::SeqCst)), (1, 0));
    let s3 = c.session(session_req(), &fetcher()).await.unwrap();
    assert_eq!((s3.build.as_str(), s3.manifest.build.as_str()), ("b2", "b2"));
    assert_eq!(b2.hits.load(Ordering::SeqCst), 1);
    assert_eq!(g.hits.load(Ordering::SeqCst), 3);
}

/// Same build id, another object (publish never does this, but the link says so): the held
/// copy does not stand in for it; the new object is downloaded and verified.
#[tokio::test]
async fn same_build_other_object_downloaded() {
    let packs = [(&pack_id()[..], "https://x/p")];
    let m1 = manifest("b1", PLATFORM);
    let mut m1b = manifest("b1", PLATFORM);
    m1b.files[0].size = 2;
    let (first, _) = session_served(&owner(), &m1, "b1", &packs, None).await;
    let (other_obj, b) = session_served(&owner(), &m1b, "b1", &packs, None).await;
    let g = gate_seq(vec![first, other_obj]).await;
    let (_t, dirs, baked) = setup(vec![g.addr.clone()], "");
    let c = GateClient::connect(&baked, &dirs);
    c.session(session_req(), &fetcher()).await.unwrap();
    let s = c.session(session_req(), &fetcher()).await.unwrap();
    assert_eq!(*s.manifest, m1b);
    assert_eq!(b.hits.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn manifest_download_failure_hides_the_link() {
    let packs = [(&pack_id()[..], "https://x/p")];
    let body = object(&owner(), &manifest("b1", PLATFORM));
    // Nothing listens there.
    let url = format!("http://{}/m.json?X-Amz-Signature=MANIFESTSECRET", dead_addr().await.api);
    let g = gate((200, session_body("b1", link_to(&url, &body), &packs, None)), ticket_ok()).await;
    let (_t, dirs, baked) = setup(vec![g.addr.clone()], "");
    let c = GateClient::connect(&baked, &dirs);
    let e = c.session(session_req(), &fetcher()).await.unwrap_err();
    assert_eq!(e, ApiError::Unreachable);
    assert!(!format!("{e} {e:?}").contains("MANIFESTSECRET"));
    assert!(!dirs.gate_cache_file.exists());
    let link = link_to(&url, &body);
    assert!(!format!("{link:?}").contains("MANIFESTSECRET"), "ManifestLink's Debug hides the URL");
}

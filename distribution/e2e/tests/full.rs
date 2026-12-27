//! The whole alpha pipeline in one process, on 127.0.0.1 only:
//! publish (DirStore) -> HTTP server over that directory -> gate (real API + game entry, fake
//! upstream) -> launcher library without a window (key, session, install, local proxy) ->
//! a "client" speaking real Minecraft pre-login packets through the proxy.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use async_trait::async_trait;
use dist_format::api::{SessionRequest, TicketRequest};
use dist_format::{GateAddr, OwnerKey, Platform, sha256_file};
use ed25519_dalek::SigningKey;
use kubache_gate::config::{GateConfig, OwnerKeyConfig};
use kubache_gate::game::NICK_MISMATCH_TEXT;
use kubache_gate::mc::write_varint;
use kubache_gate::source::{Clock, ObjectReader};
use kubache_gate::startup::{ApiLimits, Deps, Running, open_keys, start};
use kubache_publish::{DirStore, flip_and_prune, publish_build, publish_launcher};
use launcher::DataDirs;
use launcher::api::{ApiError, GateClient, VerifiedSession};
use launcher::baked::Baked;
use launcher::installed::{self, Installed};
use launcher::proxy::{ProxyEvent, ProxyHandle, start_proxy};
use launcher::update::{self, Fetcher, HttpFetcher, RealFs};
use launcher::keyfile;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio::time::{Instant, sleep, timeout};

const NICK: &str = "TestOne";
const KEY_ID: &str = "owner";
const CHANNEL: &str = "alpha";
const PLATFORM: &str = "windows-x64";
const REVOKE_POLL: Duration = Duration::from_millis(200);

// ---------------------------------------------------------------------------------------------
// Minecraft pre-login packets (the encoding the gate parses, see gate/src/mc.rs).

fn varint(v: i32) -> Vec<u8> {
    let mut out = Vec::new();
    write_varint(&mut out, v);
    out
}

fn mc_string(s: &str) -> Vec<u8> {
    let mut out = varint(s.len() as i32);
    out.extend(s.as_bytes());
    out
}

fn frame(body: &[u8]) -> Vec<u8> {
    let mut out = varint(body.len() as i32);
    out.extend(body);
    out
}

/// Handshake ("Intention"); `intent` 1 = status, 2 = login.
fn intention(intent: i32) -> Vec<u8> {
    let mut body = varint(0);
    body.extend(varint(767));
    body.extend(mc_string("127.0.0.1"));
    body.extend(25565u16.to_be_bytes());
    body.extend(varint(intent));
    frame(&body)
}

/// Login Hello: name and a 16-byte UUID.
fn login_hello(name: &str) -> Vec<u8> {
    let mut body = varint(0);
    body.extend(mc_string(name));
    body.extend([0xAB; 16]);
    frame(&body)
}

/// Whatever the game sends after Hello: opaque to the gate, must arrive unchanged.
fn tail() -> Vec<u8> {
    let mut v = frame(&[0x03]); // Login Acknowledged-like packet
    v.extend((0..1500u32).map(|i| (i * 7 % 251) as u8));
    v
}

// ---------------------------------------------------------------------------------------------
// Fake upstream game server: records every byte per connection and echoes it back.

#[derive(Clone)]
struct Upstream {
    addr: SocketAddr,
    conns: Arc<Mutex<Vec<Vec<u8>>>>,
}

impl Upstream {
    async fn start() -> Upstream {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let conns: Arc<Mutex<Vec<Vec<u8>>>> = Arc::default();
        let c2 = conns.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else { return };
                let idx = {
                    let mut g = c2.lock().unwrap();
                    g.push(Vec::new());
                    g.len() - 1
                };
                let c3 = c2.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    loop {
                        match sock.read(&mut buf).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => {
                                c3.lock().unwrap()[idx].extend_from_slice(&buf[..n]);
                                if sock.write_all(&buf[..n]).await.is_err() {
                                    return;
                                }
                            }
                        }
                    }
                });
            }
        });
        Upstream { addr, conns }
    }

    fn count(&self) -> usize {
        self.conns.lock().unwrap().len()
    }

    /// Waits until connection `idx` has received exactly `want`.
    async fn expect_bytes(&self, idx: usize, want: &[u8]) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let got = self.conns.lock().unwrap().get(idx).cloned();
            if got.as_deref() == Some(want) {
                return;
            }
            if Instant::now() > deadline {
                panic!("upstream connection {idx} got {:?} bytes, wanted {}", got.map(|g| g.len()), want.len());
            }
            sleep(Duration::from_millis(10)).await;
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Storage: the DirStore directory, served over HTTP (query string ignored) and read by the gate.

/// Downloads of signed manifests (`builds/...`) from the storage server.
static MANIFEST_GETS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

async fn serve_dir(root: PathBuf) -> SocketAddr {
    use axum::Router;
    use axum::extract::State;
    use axum::http::{StatusCode, Uri};
    async fn handler(State(root): State<PathBuf>, uri: Uri) -> (StatusCode, Vec<u8>) {
        let rel = uri.path().trim_start_matches('/');
        if rel.split('/').any(|c| c == ".." || c.is_empty()) {
            return (StatusCode::BAD_REQUEST, vec![]);
        }
        if rel.starts_with("builds/") {
            MANIFEST_GETS.fetch_add(1, Ordering::SeqCst);
        }
        let path = rel.split('/').fold(root, |p, c| p.join(c));
        match tokio::fs::read(&path).await {
            Ok(b) => (StatusCode::OK, b),
            Err(_) => (StatusCode::NOT_FOUND, vec![]),
        }
    }
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = Router::new().fallback(handler).with_state(root);
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    addr
}

/// The gate's view of the bucket: files of the same directory; presigned URLs point at the
/// local HTTP server (the signature part is ignored there).
struct DirReader {
    root: PathBuf,
    http: SocketAddr,
}

#[async_trait]
impl ObjectReader for DirReader {
    async fn get(&self, key: &str) -> Result<Option<Vec<u8>>> {
        let path = key.split('/').fold(self.root.clone(), |p, c| p.join(c));
        match tokio::fs::read(&path).await {
            Ok(b) => Ok(Some(b)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }
    fn presign_get(&self, key: &str, ttl: Duration) -> String {
        format!("http://{}/{key}?X-Amz-Signature=ignored&ttl={}", self.http, ttl.as_secs())
    }
}

// ---------------------------------------------------------------------------------------------
// Publishing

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

/// A tiny game tree; `tag` makes every build's launch binary and one resource differ.
fn game_tree(dir: &Path, launch: &str, tag: &str) -> Vec<(String, Vec<u8>)> {
    let seed = tag.bytes().fold(1u8, |a, b| a.wrapping_add(b));
    let files = vec![
        (launch.to_string(), noise(2 << 20, seed)), // above the 1 MiB "small file" limit
        ("bin/lib/native.dll".to_string(), b"native".to_vec()),
        ("resources/a/b/one.txt".to_string(), format!("one {tag}").into_bytes()),
        ("resources/c/two.txt".to_string(), b"two".to_vec()),
        ("home/jars/x.jar".to_string(), b"jar".to_vec()),
    ];
    for (p, b) in &files {
        write(dir, p, b);
    }
    files
}

struct Publisher {
    tmp: PathBuf,
    store: DirStore,
    signer: SigningKey,
}

impl Publisher {
    /// Publishes `build` for every released platform and points the channel at it.
    fn publish_and_flip(&self, build: &str) -> Vec<(String, Vec<u8>)> {
        let win = self.tmp.join(format!("tree-{build}-win"));
        let mac = self.tmp.join(format!("tree-{build}-mac"));
        let win_files = game_tree(&win, "bin/kubache.exe", build);
        game_tree(&mac, "bin/kubache", build);
        publish_build(
            &self.store,
            &self.signer,
            KEY_ID,
            build,
            &[(Platform::WindowsX64, win), (Platform::MacosArm64, mac)],
            false,
        )
        .unwrap();
        self.flip(build);
        win_files
    }

    /// Points the channel at `build` and prunes as `kubache-publish flip` does (keep 3).
    fn flip(&self, build: &str) {
        flip_and_prune(&self.store, &self.signer, KEY_ID, CHANNEL, build, Some(3), false).unwrap();
    }

    fn publish_launcher(&self, version: &str) {
        let win = self.tmp.join(format!("launcher-{version}-win.zip"));
        let mac = self.tmp.join(format!("launcher-{version}-mac.zip"));
        std::fs::write(&win, noise(5000, 11)).unwrap();
        std::fs::write(&mac, noise(5000, 12)).unwrap();
        publish_launcher(
            &self.store,
            &self.signer,
            KEY_ID,
            version,
            version,
            &[(Platform::WindowsX64, win), (Platform::MacosArm64, mac)],
        )
        .unwrap();
    }
}

// ---------------------------------------------------------------------------------------------
// Launcher steps without the window

/// session -> plan -> apply, like the worker's session/update steps.
async fn sync(client: &GateClient, dirs: &DataDirs) -> Result<(VerifiedSession, Installed, usize)> {
    let key = keyfile::load(dirs)?.context("no key file")?;
    let installed = installed::load(dirs)?;
    let fetcher = HttpFetcher::with_delays(vec![])?;
    let session = client
        .session(
            SessionRequest {
                key,
                launcher_version: "0.1.0".into(),
                platform: PLATFORM.into(),
                installed_build: installed.as_ref().map(|i| i.build.clone()),
            },
            &fetcher,
        )
        .await
        .map_err(|e| anyhow::anyhow!("session: {e}"))?;
    let plan = update::plan(&session.manifest, &session.packs, installed.as_ref(), &dirs.game, false)?;
    let to_write = plan.write.len();
    let done = update::apply(plan, &session.manifest, dirs, &fetcher, &RealFs, &|_| {})
        .await
        .map_err(|e| anyhow::anyhow!("apply: {e}"))?;
    Ok((session, done, to_write))
}

struct Proxy {
    port: u16,
    events: mpsc::Receiver<ProxyEvent>,
    _handle: ProxyHandle,
}

async fn proxy_for(client: &Arc<GateClient>, dirs: &DataDirs, build: &str) -> Proxy {
    let req = TicketRequest {
        key: keyfile::load(dirs).unwrap().unwrap(),
        platform: PLATFORM.into(),
        installed_build: build.into(),
    };
    let (tx, events) = mpsc::channel(32);
    let (port, handle) = start_proxy(client.clone(), req, tx).await.unwrap();
    Proxy { port, events, _handle: handle }
}

impl Proxy {
    async fn connect(&self) -> TcpStream {
        let s = TcpStream::connect(("127.0.0.1", self.port)).await.unwrap();
        s.set_nodelay(true).unwrap();
        s
    }

    async fn next_event(&mut self) -> ProxyEvent {
        timeout(Duration::from_secs(10), self.events.recv())
            .await
            .expect("no proxy event")
            .expect("event channel closed")
    }

    fn no_event(&mut self) {
        assert_eq!(self.events.try_recv().ok(), None, "unexpected proxy event");
    }
}

async fn read_exact(s: &mut TcpStream, n: usize) -> Vec<u8> {
    let mut buf = vec![0u8; n];
    timeout(Duration::from_secs(5), s.read_exact(&mut buf)).await.expect("read timed out").unwrap();
    buf
}

/// Reads until EOF or a reset; panics if the connection stays open past `limit`.
async fn read_to_close(s: &mut TcpStream, limit: Duration) -> Vec<u8> {
    let mut out = Vec::new();
    let mut buf = [0u8; 1024];
    let deadline = Instant::now() + limit;
    loop {
        match timeout(deadline.saturating_duration_since(Instant::now()), s.read(&mut buf)).await {
            Err(_) => panic!("connection still open after {limit:?}"),
            Ok(Ok(0)) | Ok(Err(_)) => return out,
            Ok(Ok(n)) => out.extend_from_slice(&buf[..n]),
        }
    }
}

/// A full login through the proxy: Intention, Hello, then opaque tail; the fake upstream must
/// receive exactly these bytes and echo them back.
async fn login_ok(proxy: &mut Proxy, up: &Upstream, nick: &str) -> TcpStream {
    let before = up.count();
    let mut s = proxy.connect().await;
    let mut sent = intention(2);
    s.write_all(&sent).await.unwrap();
    let hello = login_hello(nick);
    s.write_all(&hello).await.unwrap();
    sent.extend(&hello);
    let t = tail();
    s.write_all(&t).await.unwrap();
    sent.extend(&t);
    up.expect_bytes(before, &sent).await;
    assert_eq!(read_exact(&mut s, sent.len()).await, sent, "echo from upstream through the gate");
    proxy.no_event();
    s
}

// ---------------------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn full_cycle() {
    timeout(Duration::from_secs(60), run()).await.expect("e2e test exceeded 60 s").unwrap();
}

async fn run() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().to_path_buf();
    let bucket = root.join("bucket");
    std::fs::create_dir_all(&bucket)?;

    // Owner key, generated here; the gate and the launcher both trust only its public half.
    let signer = SigningKey::generate(&mut rand::rngs::OsRng);
    let pub_b64 = {
        use base64::Engine;
        base64::engine::general_purpose::STANDARD.encode(signer.verifying_key().to_bytes())
    };
    let publisher = Publisher { tmp: root.clone(), store: DirStore { root: bucket.clone() }, signer };

    // Publish build b1 and launcher 0.1.0, flip the channel.
    let b1_files = publisher.publish_and_flip("b1");
    publisher.publish_launcher("0.1.0");

    // Storage over HTTP, fake upstream, gate.
    let http = serve_dir(bucket.clone()).await;
    let up = Upstream::start().await;
    let skew = Arc::new(AtomicI64::new(0));
    let clock: Clock = {
        let skew = skew.clone();
        Arc::new(move || {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_secs() as i64;
            now + skew.load(Ordering::SeqCst)
        })
    };
    let gate_dir = root.join("gate");
    let cfg = GateConfig {
        api_listen: "127.0.0.1:0".parse()?,
        game_listen: "127.0.0.1:0".parse()?,
        upstream: up.addr,
        data_dir: gate_dir.clone(),
        channel: CHANNEL.into(),
        owner_keys: vec![OwnerKeyConfig { id: KEY_ID.into(), key: pub_b64 }],
        presign_ttl_secs: 3600,
        // Never used: the reader below is a directory, not S3.
        s3: dist_format::S3Config {
            endpoint: "http://127.0.0.1:1".into(),
            region: "none".into(),
            bucket: "none".into(),
            access_key: "none".into(),
            secret_key: "none".into(),
            path_style: true,
        },
    };
    let reader = Arc::new(DirReader { root: bucket.clone(), http });
    let gate: Running =
        start(cfg, Deps { reader, clock, revoke_poll: REVOKE_POLL, limits: ApiLimits::default() })
            .await
            .context("starting the gate")?;

    // Tester key from the gate's key store (same sqlite file the gate reads).
    let tester_key = open_keys(&gate_dir)?.add(NICK)?;

    // Launcher: baked trust (owner key + gate address with the certificate pin), data dir with
    // a Cyrillic, spaced profile name.
    let baked = Baked {
        gates_url: String::new(),
        owner_keys: vec![OwnerKey { id: KEY_ID.into(), key: publisher.signer.verifying_key() }],
        gates: vec![GateAddr {
            api: gate.api_addr.to_string(),
            game: gate.game_addr.to_string(),
            cert_sha256: gate.cert_sha256.clone(),
        }],
    };
    let dirs = DataDirs::at(&root.join("Пользователь Тест").join("Kubache"));
    keyfile::save(&dirs, &tester_key)?;
    let client = Arc::new(GateClient::connect(&baked, &dirs));

    // --- Phase 1: install b1 -------------------------------------------------------------
    // The session links to the signed manifest; the launcher downloads it from storage.
    let (session, inst, written) = sync(&client, &dirs).await?;
    assert_eq!(session.nick, NICK);
    assert_eq!(session.build, "b1");
    assert_eq!(MANIFEST_GETS.load(Ordering::SeqCst), 1);
    let manifest_object = std::fs::read(bucket.join("builds").join("b1").join(format!("{PLATFORM}.json")))?;
    assert_eq!(session.manifest_sha256, dist_format::sha256_hex(&manifest_object));
    assert_eq!(inst.build, "b1");
    assert_eq!(written, b1_files.len());
    for (path, bytes) in &b1_files {
        let on_disk = std::fs::read(dirs.game.join(path)).with_context(|| path.clone())?;
        assert_eq!(&on_disk, bytes, "installed {path}");
    }
    // The signed launcher release arrives with a working download link.
    let (release, url) = session.launcher.clone().context("session has no launcher info")?;
    assert_eq!(release.latest, "0.1.0");
    let dl = root.join("launcher-download");
    HttpFetcher::with_delays(vec![])?.fetch(&url, &dl, &|_| {}).await?;
    let (sha, size) = sha256_file(&dl)?;
    let rf = &release.files[&Platform::WindowsX64];
    assert_eq!((sha, size), (rf.sha256.clone(), rf.size));
    // A second run has nothing to do, and reuses the manifest it already verified.
    let (_, _, written2) = sync(&client, &dirs).await?;
    assert_eq!(written2, 0, "up-to-date install writes nothing");
    assert_eq!(MANIFEST_GETS.load(Ordering::SeqCst), 1, "same build: manifest not downloaded again");

    // --- Phase 1: play ---------------------------------------------------------------------
    let mut proxy = proxy_for(&client, &dirs, "b1").await;

    // Login: the fake upstream gets exactly what the client sent after the gate's OK.
    let mut s = login_ok(&mut proxy, &up, NICK).await;
    drop(s);

    // Status ping passes through without a nick check, and is its own connection.
    let before = up.count();
    let mut st = proxy.connect().await;
    let mut ping = intention(1);
    ping.extend(frame(&[0x00])); // Status Request
    st.write_all(&ping).await?;
    up.expect_bytes(before, &ping).await;
    assert_eq!(read_exact(&mut st, ping.len()).await, ping);
    drop(st);
    assert_eq!(up.count(), before + 1);
    proxy.no_event();

    // Reconnect after the ping: another connection, another ticket, passes again.
    s = login_ok(&mut proxy, &up, NICK).await;
    drop(s);

    // A nick that differs from the key's: refused with the Russian text, upstream never sees it.
    let before = up.count();
    let mut bad = proxy.connect().await;
    bad.write_all(&intention(2)).await?;
    bad.write_all(&login_hello("Other")).await?;
    let reply = read_to_close(&mut bad, Duration::from_secs(5)).await;
    assert!(
        reply.windows(NICK_MISMATCH_TEXT.len()).any(|w| w == NICK_MISMATCH_TEXT.as_bytes()),
        "login disconnect must carry the nick-mismatch text, got {reply:?}"
    );
    sleep(Duration::from_millis(100)).await;
    assert_eq!(up.count(), before, "a wrong nick must not even open an upstream connection");
    proxy.no_event();

    // --- Phase 2: a new build ------------------------------------------------------------------
    let b2_files = publisher.publish_and_flip("b2");
    // The gate caches the channel for 30 s: move its clock past that instead of sleeping.
    skew.fetch_add(31, Ordering::SeqCst);

    // The old proxy still asks tickets for installed build b1: the API refuses.
    let mut c = proxy.connect().await;
    let reply = read_to_close(&mut c, Duration::from_secs(5)).await;
    assert!(reply.is_empty());
    assert_eq!(proxy.next_event().await, ProxyEvent::TicketFailed(ApiError::OutdatedBuild));

    // The launcher syncs again: only changed files are written, then a fresh proxy passes.
    let (session2, inst2, written3) = sync(&client, &dirs).await?;
    assert_eq!(session2.build, "b2");
    assert_eq!(MANIFEST_GETS.load(Ordering::SeqCst), 2, "new build: its manifest is downloaded");
    assert_eq!(inst2.build, "b2");
    assert!(written3 > 0 && written3 < b2_files.len() + 1, "update writes the changed files, wrote {written3}");
    for (path, bytes) in &b2_files {
        assert_eq!(&std::fs::read(dirs.game.join(path))?, bytes, "updated {path}");
    }
    let mut proxy2 = proxy_for(&client, &dirs, "b2").await;
    let live = login_ok(&mut proxy2, &up, NICK).await;
    drop(live);

    // --- Rollback: the channel back to b1, still in the store (keep 3); nothing is rebuilt ------
    publisher.flip("b1");
    skew.fetch_add(31, Ordering::SeqCst);
    let mut c = proxy2.connect().await;
    let reply = read_to_close(&mut c, Duration::from_secs(5)).await;
    assert!(reply.is_empty());
    assert_eq!(proxy2.next_event().await, ProxyEvent::TicketFailed(ApiError::OutdatedBuild));
    let (session3, inst3, written4) = sync(&client, &dirs).await?;
    assert_eq!(session3.build, "b1", "the gate serves the rolled-back build");
    assert_eq!(inst3.build, "b1", "the launcher installs a build older than its own");
    assert!(written4 > 0, "rollback writes b1's files back");
    for (path, bytes) in &b1_files {
        assert_eq!(&std::fs::read(dirs.game.join(path))?, bytes, "rolled back {path}");
    }
    let mut proxy2 = proxy_for(&client, &dirs, "b1").await;
    let mut live = login_ok(&mut proxy2, &up, NICK).await;

    // --- Revocation ----------------------------------------------------------------------------
    // The connection is established and idle. `key revoke` must cut it within the watcher interval.
    let started = Instant::now();
    open_keys(&gate_dir)?.revoke(NICK)?;
    let cut = read_to_close(&mut live, Duration::from_secs(5)).await;
    assert!(cut.is_empty(), "nothing is sent on a revoked connection");
    let took = started.elapsed();
    assert!(took < Duration::from_secs(3), "revoked connection was cut after {took:?}");

    // A new connection with the revoked key is refused at the ticket request.
    let mut c = proxy2.connect().await;
    let reply = read_to_close(&mut c, Duration::from_secs(5)).await;
    assert!(reply.is_empty());
    assert_eq!(proxy2.next_event().await, ProxyEvent::TicketFailed(ApiError::Revoked));
    // And so is a session.
    match sync(&client, &dirs).await {
        Err(e) if e.to_string().contains("revoked") => {}
        other => bail!("session with a revoked key: {:?}", other.map(|(s, _, _)| s.build)),
    }

    gate.shutdown().await;
    Ok(())
}

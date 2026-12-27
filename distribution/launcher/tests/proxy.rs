use dist_format::api::TicketRequest;
use dist_format::sha256_hex;
use launcher::DataDirs;
use launcher::api::{ApiError, TicketSource};
use dist_format::report_token::{ReportToken, TOKEN_ENV};
use launcher::game::{game_command, spawn_game};
use launcher::proxy::{ProxyEvent, start_proxy};
use std::ffi::OsStr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio::time::timeout;
use tokio_rustls::TlsAcceptor;

struct Stub {
    n: AtomicUsize,
    fail: Option<ApiError>,
    addr: String,
    pin: String,
}

#[async_trait::async_trait]
impl TicketSource for Stub {
    async fn ticket(&self, _req: TicketRequest) -> Result<String, ApiError> {
        if let Some(e) = &self.fail {
            return Err(e.clone());
        }
        Ok(format!("ticket-{}", self.n.fetch_add(1, Ordering::SeqCst)))
    }
    fn game_addr(&self) -> (String, String) {
        (self.addr.clone(), self.pin.clone())
    }
}

fn req() -> TicketRequest {
    TicketRequest { key: "kb1-x".into(), platform: "windows-x64".into(), installed_build: "b1".into() }
}

#[derive(Clone, Copy)]
enum Mode {
    /// Answer `code`; after 0, echo.
    Code(u8),
    /// Check that nothing but the preamble arrived for a while, then answer 0 and echo.
    CheckSilenceThenOk,
}

struct FakeGate {
    addr: String,
    pin: String,
    /// Raw preamble (6 header bytes + ticket) per connection.
    seen: mpsc::UnboundedReceiver<Vec<u8>>,
    /// Number of bytes that arrived before the code, beyond the preamble.
    extra_before_code: Arc<AtomicUsize>,
}

async fn fake_gate(mode: Mode) -> FakeGate {
    let ck = rcgen::generate_simple_self_signed(vec!["kubache-gate".to_string()]).unwrap();
    let pin = sha256_hex(ck.cert.der().as_ref());
    let key = rustls::pki_types::PrivateKeyDer::try_from(ck.signing_key.serialize_der()).unwrap();
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    #[allow(deprecated)]
    let cfg = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![ck.cert.der().clone()], key)
        .unwrap();
    let acceptor = TlsAcceptor::from(Arc::new(cfg));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let (tx, seen) = mpsc::unbounded_channel();
    let extra = Arc::new(AtomicUsize::new(0));
    let extra2 = extra.clone();
    tokio::spawn(async move {
        loop {
            let (sock, _) = listener.accept().await.unwrap();
            let acceptor = acceptor.clone();
            let tx = tx.clone();
            let extra = extra2.clone();
            tokio::spawn(async move {
                let Ok(mut tls) = acceptor.accept(sock).await else { return };
                let mut head = [0u8; 6];
                tls.read_exact(&mut head).await.unwrap();
                let len = u16::from_be_bytes([head[4], head[5]]) as usize;
                let mut t = vec![0u8; len];
                tls.read_exact(&mut t).await.unwrap();
                let mut all = head.to_vec();
                all.extend(t);
                tx.send(all).unwrap();
                let code = match mode {
                    Mode::Code(c) => c,
                    Mode::CheckSilenceThenOk => {
                        let mut b = [0u8; 64];
                        if let Ok(Ok(n)) = timeout(Duration::from_millis(400), tls.read(&mut b)).await {
                            extra.fetch_add(n.max(1), Ordering::SeqCst);
                        }
                        0
                    }
                };
                tls.write_all(&[code]).await.unwrap();
                tls.flush().await.unwrap();
                if code != 0 {
                    return;
                }
                let mut buf = [0u8; 256];
                loop {
                    match tls.read(&mut buf).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => {
                            if tls.write_all(&buf[..n]).await.is_err() {
                                return;
                            }
                            let _ = tls.flush().await;
                        }
                    }
                }
            });
        }
    });
    FakeGate { addr, pin, seen, extra_before_code: extra }
}

fn stub_for(g: &FakeGate) -> Arc<Stub> {
    Arc::new(Stub { n: AtomicUsize::new(0), fail: None, addr: g.addr.clone(), pin: g.pin.clone() })
}

async fn echo_roundtrip(port: u16, msg: &[u8]) {
    let mut s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    s.write_all(msg).await.unwrap();
    let mut got = vec![0u8; msg.len()];
    timeout(Duration::from_secs(5), s.read_exact(&mut got)).await.unwrap().unwrap();
    assert_eq!(got, msg);
}

#[tokio::test]
async fn preamble_bytes_exact() {
    let mut g = fake_gate(Mode::Code(0)).await;
    let (tx, _rx) = mpsc::channel(8);
    let (port, _h) = start_proxy(stub_for(&g), req(), tx).await.unwrap();
    echo_roundtrip(port, b"hello gate").await;
    let seen = g.seen.recv().await.unwrap();
    let mut want = b"KBG1".to_vec();
    want.extend_from_slice(&8u16.to_be_bytes());
    want.extend_from_slice(b"ticket-0");
    assert_eq!(seen, want);
}

#[tokio::test]
async fn new_ticket_per_connection() {
    let mut g = fake_gate(Mode::Code(0)).await;
    let (tx, _rx) = mpsc::channel(8);
    let stub = stub_for(&g);
    let (port, _h) = start_proxy(stub.clone(), req(), tx).await.unwrap();
    echo_roundtrip(port, b"a").await;
    echo_roundtrip(port, b"b").await;
    assert_eq!(stub.n.load(Ordering::SeqCst), 2);
    let a = g.seen.recv().await.unwrap();
    let b = g.seen.recv().await.unwrap();
    assert_ne!(a, b);
}

#[tokio::test]
async fn rejection_surfaces_event() {
    let g = fake_gate(Mode::Code(4)).await;
    let (tx, mut rx) = mpsc::channel(8);
    let (port, _h) = start_proxy(stub_for(&g), req(), tx).await.unwrap();
    let mut s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let ev = timeout(Duration::from_secs(5), rx.recv()).await.unwrap().unwrap();
    assert_eq!(ev, ProxyEvent::Rejected(4));
    // The game socket is closed.
    let mut b = [0u8; 8];
    let n = timeout(Duration::from_secs(5), s.read(&mut b)).await.unwrap().unwrap_or(0);
    assert_eq!(n, 0);
}

#[tokio::test]
async fn no_bytes_forwarded_before_code() {
    let g = fake_gate(Mode::CheckSilenceThenOk).await;
    let (tx, _rx) = mpsc::channel(8);
    let (port, _h) = start_proxy(stub_for(&g), req(), tx).await.unwrap();
    // The game side speaks at once; the bytes must wait until the code arrived.
    echo_roundtrip(port, b"eager game bytes").await;
    assert_eq!(g.extra_before_code.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn gate_unreachable_event() {
    let dead = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = dead.local_addr().unwrap().to_string();
    drop(dead);
    let stub = Arc::new(Stub { n: AtomicUsize::new(0), fail: None, addr, pin: "ab".repeat(32) });
    let (tx, mut rx) = mpsc::channel(8);
    let (port, _h) = start_proxy(stub, req(), tx).await.unwrap();
    let _s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let ev = timeout(Duration::from_secs(5), rx.recv()).await.unwrap().unwrap();
    assert_eq!(ev, ProxyEvent::GateUnreachable);
}

#[tokio::test]
async fn ticket_failure_event() {
    let stub = Arc::new(Stub {
        n: AtomicUsize::new(0),
        fail: Some(ApiError::Revoked),
        addr: "127.0.0.1:1".into(),
        pin: "ab".repeat(32),
    });
    let (tx, mut rx) = mpsc::channel(8);
    let (port, _h) = start_proxy(stub, req(), tx).await.unwrap();
    let _s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let ev = timeout(Duration::from_secs(5), rx.recv()).await.unwrap().unwrap();
    assert_eq!(ev, ProxyEvent::TicketFailed(ApiError::Revoked));
}

#[tokio::test]
async fn pin_mismatch_is_unreachable() {
    let g = fake_gate(Mode::Code(0)).await;
    let stub = Arc::new(Stub {
        n: AtomicUsize::new(0),
        fail: None,
        addr: g.addr.clone(),
        pin: "cd".repeat(32),
    });
    let (tx, mut rx) = mpsc::channel(8);
    let (port, _h) = start_proxy(stub, req(), tx).await.unwrap();
    let _s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let ev = timeout(Duration::from_secs(5), rx.recv()).await.unwrap().unwrap();
    assert_eq!(ev, ProxyEvent::GateUnreachable);
}

#[tokio::test]
async fn stop_closes_listener_and_connections() {
    let g = fake_gate(Mode::Code(0)).await;
    let (tx, _rx) = mpsc::channel(8);
    let (port, h) = start_proxy(stub_for(&g), req(), tx).await.unwrap();
    let mut live = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    live.write_all(b"x").await.unwrap();
    let mut b = [0u8; 1];
    live.read_exact(&mut b).await.unwrap();
    h.stop();
    let n = timeout(Duration::from_secs(5), live.read(&mut b)).await.unwrap().unwrap_or(0);
    assert_eq!(n, 0);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(TcpStream::connect(("127.0.0.1", port)).await.is_err());
}

fn cyr_dirs() -> (tempfile::TempDir, DataDirs) {
    let tmp = tempfile::tempdir().unwrap();
    let dirs = DataDirs::at(&tmp.path().join("Пользователь Тест").join("Kubache"));
    (tmp, dirs)
}

#[test]
fn game_command_args() {
    let (_t, dirs) = cyr_dirs();
    let cmd = game_command(&dirs, "bin/sunrise.exe", "Cyrille", 5555, None).unwrap();
    let args: Vec<&OsStr> = cmd.get_args().collect();
    let home = dirs.game_home();
    let res = dirs.game_resources();
    let want: Vec<&OsStr> = vec![
        "--home".as_ref(),
        home.as_os_str(),
        "--resources".as_ref(),
        res.as_os_str(),
        "--game-dir".as_ref(),
        dirs.play.as_os_str(),
        "--server".as_ref(),
        "127.0.0.1:5555".as_ref(),
        "--name".as_ref(),
        "Cyrille".as_ref(),
    ];
    assert_eq!(args, want);
    assert_eq!(cmd.get_program(), dirs.game.join("bin/sunrise.exe").as_os_str());
    assert_eq!(cmd.get_current_dir(), Some(dirs.play.as_path()));
    let envs: Vec<_> = cmd.get_envs().collect();
    assert!(envs.contains(&(OsStr::new("SUNRISE_HOME"), Some(home.as_os_str()))));
    assert!(envs.contains(&(OsStr::new("SUNRISE_LAUNCHER_NO_SELF_UPDATE"), Some(OsStr::new("1")))));
    // The self-update marker of a restarted launcher never reaches the game.
    assert!(envs.contains(&(OsStr::new(launcher::selfupdate::UPDATED_TO_ENV), None)));
    // Without a token the game gets none, not even one the launcher itself was started with.
    assert!(envs.contains(&(OsStr::new(TOKEN_ENV), None)));
    assert_eq!(envs.len(), 4);

    let token = ReportToken("body.sig".into());
    let cmd = game_command(&dirs, "bin/sunrise.exe", "Cyrille", 5555, Some(&token)).unwrap();
    assert!(cmd.get_envs().any(|e| e == (OsStr::new(TOKEN_ENV), Some(OsStr::new("body.sig")))));
    assert!(cmd.get_args().all(|a| a != "body.sig"));
}

#[test]
fn game_command_rejects_unsafe_launch() {
    let (_t, dirs) = cyr_dirs();
    for bad in ["../evil.exe", "/abs/x", "a/../../b", "", "C:/x.exe"] {
        assert!(game_command(&dirs, bad, "n", 1, None).is_err(), "{bad}");
    }
}

#[test]
fn spawn_game_logs_and_truncates() {
    let (_t, dirs) = cyr_dirs();
    std::fs::create_dir_all(&dirs.play).unwrap();
    std::fs::write(dirs.play.join("client.log"), "old old old old old old").unwrap();
    // `cargo` is on PATH while tests run; --version writes to stdout, an unknown flag to stderr.
    let mut cmd = std::process::Command::new(env!("CARGO"));
    cmd.arg("--version").current_dir(&dirs.play);
    let mut child = spawn_game(&dirs, cmd).unwrap();
    assert!(child.wait().unwrap().success());
    let log = std::fs::read_to_string(dirs.play.join("client.log")).unwrap();
    assert!(log.starts_with("cargo "), "{log:?}");
    assert!(!log.contains("old"));
}

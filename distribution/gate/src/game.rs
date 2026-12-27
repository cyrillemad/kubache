//! Game entry: TLS listener, `KBG1` ticket preamble, Minecraft handshake/login check, then a
//! verbatim TCP proxy to the game server, plus a watcher that kills live connections of
//! revoked testers.
//!
//! Wire protocol from the launcher: `b"KBG1"` + u16 BE length + ticket bytes (length 1..=1024).
//! The gate answers with one byte: 0 OK, 1 bad ticket, 2 expired, 3 replay, 4 old build,
//! 5 key revoked, 6 internal error; after a non-zero code it closes the connection.
//!
//! The upstream is contacted only after code 0 and, for a login, after the Login Hello name
//! matched the ticket nick. Every TCP connection needs its own ticket; a status ping
//! (intent 1) passes without a nick check.
//!
//! Logging: one line per connection with peer IP, nick (if known) and code; never the ticket.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Notify, Semaphore};
use tokio::time::timeout;
use tokio_rustls::TlsAcceptor;

use crate::keys::KeyStore;
use crate::limits::{DropLog, PerIp};
use crate::mc;
use crate::source::{ChannelSource, Clock};
use crate::ticket::{MAX_TICKET_LEN, ReplayGuard, TicketClaims, TicketError, TicketSigner};

pub const MAGIC: &[u8; 4] = b"KBG1";
pub const TLS_TIMEOUT: Duration = Duration::from_secs(10);
pub const PREAMBLE_TIMEOUT: Duration = Duration::from_secs(10);
/// Intention + Login Hello must arrive within this long.
pub const LOGIN_TIMEOUT: Duration = Duration::from_secs(10);
pub const UPSTREAM_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// Revocation polls re-read this many seconds before the previous query.
pub const REVOKE_OVERLAP_SECS: i64 = 10;
/// Bound on the channel and key-database step of `authorize`.
pub const BACKEND_TIMEOUT: Duration = Duration::from_secs(15);
/// Most bytes buffered before the login packets are complete.
pub const MAX_PRELOGIN: usize = 8 * 1024;
/// Most simultaneous connections on the game listener; checked before the TLS handshake.
pub const MAX_CONNECTIONS: usize = 256;
/// Most simultaneous game connections from one IP, so one host cannot hold all the slots.
/// A launcher needs one per game connection (plus short status pings).
pub const MAX_PER_IP: usize = 8;
pub const NICK_MISMATCH_TEXT: &str = "Ник не совпадает с ключом";

const CODE_OK: u8 = 0;
const CODE_BAD: u8 = 1;
const CODE_EXPIRED: u8 = 2;
const CODE_REPLAY: u8 = 3;
const CODE_OLD_BUILD: u8 = 4;
const CODE_REVOKED: u8 = 5;
const CODE_INTERNAL: u8 = 6;

type Handles = HashMap<u64, Arc<Notify>>;

pub struct GameState {
    pub keys: Arc<Mutex<KeyStore>>,
    pub source: Arc<ChannelSource>,
    pub signer: TicketSigner,
    pub replay: ReplayGuard,
    pub clock: Clock,
    pub upstream: SocketAddr,
    /// How often the watcher re-queries the key database for revocations.
    pub revoke_poll: Duration,
    /// Lowercased nick -> handles of its live connections.
    live: Mutex<HashMap<String, Handles>>,
    next_id: AtomicU64,
}

impl GameState {
    pub fn new(
        keys: Arc<Mutex<KeyStore>>,
        source: Arc<ChannelSource>,
        signer: TicketSigner,
        replay: ReplayGuard,
        clock: Clock,
        upstream: SocketAddr,
        revoke_poll: Duration,
    ) -> Self {
        Self {
            keys,
            source,
            signer,
            replay,
            clock,
            upstream,
            revoke_poll,
            live: Mutex::new(HashMap::new()),
            next_id: AtomicU64::new(0),
        }
    }

    /// Number of registered live connections (all nicks).
    pub fn live_connections(&self) -> usize {
        self.live_lock().values().map(|h| h.len()).sum()
    }

    fn live_lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Handles>> {
        self.live.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn register(self: &Arc<Self>, nick: &str) -> Registration {
        let nick = nick.to_ascii_lowercase();
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let cancel = Arc::new(Notify::new());
        self.live_lock().entry(nick.clone()).or_default().insert(id, cancel.clone());
        Registration { state: self.clone(), nick, id, cancel }
    }

    /// Wakes every live connection of `nick`. `notify_one` keeps a permit, so a connection
    /// that has not started waiting yet is still cancelled.
    fn cancel_nick(&self, nick: &str) -> usize {
        let live = self.live_lock();
        let Some(handles) = live.get(&nick.to_ascii_lowercase()) else { return 0 };
        for h in handles.values() {
            h.notify_one();
        }
        handles.len()
    }
}

/// A live connection's entry in the registry; removed on drop.
struct Registration {
    state: Arc<GameState>,
    nick: String,
    id: u64,
    cancel: Arc<Notify>,
}

impl Drop for Registration {
    fn drop(&mut self) {
        let mut live = self.state.live_lock();
        if let Some(h) = live.get_mut(&self.nick) {
            h.remove(&self.id);
            if h.is_empty() {
                live.remove(&self.nick);
            }
        }
    }
}

struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

fn unix_now() -> i64 {
    // The key database stamps revocations with the system clock, so the watcher uses it too.
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// Accepts connections until the future is dropped. Also runs the revocation watcher.
pub async fn serve_game(listener: TcpListener, tls: TlsAcceptor, state: Arc<GameState>) {
    let _watcher = AbortOnDrop(tokio::spawn(watch_revocations(state.clone())));
    let slots = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    let per_ip = PerIp::new(MAX_PER_IP);
    let drops = DropLog::new("game");
    loop {
        match listener.accept().await {
            Ok((sock, peer)) => {
                // Caps before any handshake work; a full gate drops the TCP connection at once.
                let Ok(permit) = slots.clone().try_acquire_owned() else {
                    drops.dropped(peer.ip(), &format!("all {MAX_CONNECTIONS} slots in use"));
                    continue;
                };
                let Some(ip_permit) = per_ip.try_acquire(peer.ip()) else {
                    drops.dropped(peer.ip(), &format!("{MAX_PER_IP} connections from this IP already"));
                    continue;
                };
                let (tls, state) = (tls.clone(), state.clone());
                tokio::spawn(async move {
                    let _permits = (permit, ip_permit);
                    handle_connection(sock, peer, tls, state).await;
                });
            }
            Err(e) => {
                eprintln!("gate: game accept failed: {e}");
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        }
    }
}

async fn watch_revocations(state: Arc<GameState>) {
    let mut since = unix_now() - REVOKE_OVERLAP_SECS;
    loop {
        tokio::time::sleep(state.revoke_poll).await;
        let query_ts = unix_now();
        let keys = state.keys.clone();
        let r = tokio::task::spawn_blocking(move || {
            keys.lock().unwrap_or_else(|e| e.into_inner()).revoked_since(since)
        })
        .await;
        match r {
            Ok(Ok(nicks)) => {
                for nick in nicks {
                    let n = state.cancel_nick(&nick);
                    if n > 0 {
                        eprintln!("gate: game revoked nick={nick} connections_cut={n}");
                    }
                }
                // Overlap: the CLI stamps `revoked` before it gets the SQLite write lock (up to
                // the 5 s busy timeout), so a commit can land after this query with a timestamp
                // older than `query_ts`. Re-reading the last seconds is harmless (cancelling a
                // cancelled or absent nick is a no-op).
                since = query_ts - REVOKE_OVERLAP_SECS;
            }
            Ok(Err(e)) => eprintln!("gate: revocation poll failed: {e}"),
            Err(e) => eprintln!("gate: revocation poll failed: {e}"),
        }
    }
}

/// How a connection ended: gate code and a short reason for the log.
struct Outcome {
    /// `None`: the connection ended before the gate could send a code.
    code: Option<u8>,
    what: &'static str,
}

fn out(code: u8, what: &'static str) -> Outcome {
    Outcome { code: Some(code), what }
}

fn no_code(what: &'static str) -> Outcome {
    Outcome { code: None, what }
}

async fn handle_connection(sock: TcpStream, peer: SocketAddr, tls: TlsAcceptor, state: Arc<GameState>) {
    let mut nick: Option<String> = None;
    let o = run(sock, tls, &state, &mut nick).await;
    let nick = nick.as_deref().unwrap_or("-");
    match o.code {
        Some(c) => eprintln!("gate: game peer={} nick={nick} code={c} {}", peer.ip(), o.what),
        None => eprintln!("gate: game peer={} nick={nick} {}", peer.ip(), o.what),
    }
}

async fn run(sock: TcpStream, tls: TlsAcceptor, state: &Arc<GameState>, nick: &mut Option<String>) -> Outcome {
    let _ = sock.set_nodelay(true);
    let mut stream = match timeout(TLS_TIMEOUT, tls.accept(sock)).await {
        Ok(Ok(s)) => s,
        Ok(Err(_)) => return no_code("tls_failed"),
        Err(_) => return no_code("tls_failed (timeout)"),
    };

    let ticket = match timeout(PREAMBLE_TIMEOUT, read_preamble(&mut stream)).await {
        Ok(Ok(Some(t))) => t,
        Ok(Ok(None)) => return reject(&mut stream, CODE_BAD, "bad preamble").await,
        Ok(Err(_)) => return no_code("preamble read failed"),
        Err(_) => return no_code("preamble timeout"),
    };

    let (reg, db_nick) = match authorize(state, &ticket, nick).await {
        Ok(v) => v,
        Err((code, what)) => return reject(&mut stream, code, what).await,
    };

    if timeout(Duration::from_secs(5), async {
        stream.write_all(&[CODE_OK]).await?;
        stream.flush().await
    })
    .await
    .map_or(true, |r| r.is_err())
    {
        return no_code("could not send code");
    }

    // Everything past this point dies with the registration when the tester is revoked.
    tokio::select! {
        o = session(&mut stream, state, &db_nick) => o,
        _ = reg.cancel.notified() => out(CODE_OK, "cut: key revoked"),
    }
}

/// Reads `KBG1` + u16 length + ticket. `Ok(None)` for a bad magic, length or encoding.
async fn read_preamble<S: AsyncRead + Unpin>(s: &mut S) -> std::io::Result<Option<String>> {
    let mut magic = [0u8; 4];
    s.read_exact(&mut magic).await?;
    if &magic != MAGIC {
        return Ok(None);
    }
    let mut len = [0u8; 2];
    s.read_exact(&mut len).await?;
    let len = u16::from_be_bytes(len) as usize;
    if len == 0 || len > MAX_TICKET_LEN {
        return Ok(None);
    }
    let mut ticket = vec![0u8; len];
    s.read_exact(&mut ticket).await?;
    Ok(String::from_utf8(ticket).ok())
}

async fn reject<S: AsyncWrite + Unpin>(stream: &mut S, code: u8, what: &'static str) -> Outcome {
    let _ = timeout(Duration::from_secs(5), async {
        stream.write_all(&[code]).await?;
        stream.flush().await?;
        stream.shutdown().await
    })
    .await;
    out(code, what)
}

/// Ticket, replay, build and key checks, in this order. Registers the connection before the
/// key lookup so a revocation landing in between is still seen by the watcher.
async fn authorize(
    state: &Arc<GameState>,
    ticket: &str,
    nick_out: &mut Option<String>,
) -> Result<(Registration, String), (u8, &'static str)> {
    let now = (state.clock)();
    let claims = state.signer.verify(ticket, now).map_err(|e| match e {
        TicketError::Bad => (CODE_BAD, "bad ticket"),
        TicketError::Expired => (CODE_EXPIRED, "expired ticket"),
    })?;
    *nick_out = Some(claims.nick.clone());
    if !state.replay.check_and_store(&claims.nonce, claims.exp, now) {
        return Err((CODE_REPLAY, "replayed ticket"));
    }
    match timeout(BACKEND_TIMEOUT, backend_checks(state, &claims)).await {
        Ok(Ok(v)) => Ok(v),
        Ok(Err(e)) => Err(e),
        Err(_) => {
            eprintln!("gate: game channel/key check timed out");
            Err((CODE_INTERNAL, "backend timeout"))
        }
    }
}

/// Channel build check and key lookup. Returns the registration and the nick as stored in the
/// key database (the lookup ignores case, the login check does not).
async fn backend_checks(
    state: &Arc<GameState>,
    claims: &TicketClaims,
) -> Result<(Registration, String), (u8, &'static str)> {
    let cur = match state.source.current(claims.platform).await {
        Ok(Some(c)) => c,
        Ok(None) => return Err((CODE_OLD_BUILD, "no build for platform")),
        Err(e) => {
            eprintln!("gate: game channel unavailable: {e}");
            return Err((CODE_INTERNAL, "storage error"));
        }
    };
    if cur.build != claims.build {
        return Err((CODE_OLD_BUILD, "old build"));
    }

    let reg = state.register(&claims.nick);
    let keys = state.keys.clone();
    let nick = claims.nick.clone();
    let row = tokio::task::spawn_blocking(move || {
        keys.lock().unwrap_or_else(|e| e.into_inner()).by_nick(&nick)
    })
    .await;
    match row {
        Ok(Ok(Some(r))) if r.revoked.is_none() => Ok((reg, r.nick)),
        Ok(Ok(_)) => Err((CODE_REVOKED, "key missing or revoked")),
        Ok(Err(e)) => {
            eprintln!("gate: game key lookup failed: {e}");
            Err((CODE_INTERNAL, "key database error"))
        }
        Err(e) => {
            eprintln!("gate: game key lookup failed: {e}");
            Err((CODE_INTERNAL, "key database error"))
        }
    }
}

enum Pre {
    /// Login packets (or a status request) look fine: forward these exact bytes.
    Forward(Vec<u8>, &'static str),
    NickMismatch,
    Close(&'static str),
}

/// Reads Intention and, for a login, Login Hello. Buffers everything it reads.
async fn read_prelogin<S: AsyncRead + Unpin>(s: &mut S, nick: &str) -> Pre {
    let mut buf: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 2048];
    let mut login_from: Option<usize> = None;
    loop {
        match login_from {
            None => match mc::read_frame(&buf) {
                Err(_) => return Pre::Close("bad frame"),
                Ok(None) => {}
                Ok(Some((used, body))) => {
                    let Ok(i) = mc::parse_intention(&body) else {
                        return Pre::Close("bad handshake");
                    };
                    match i.intent {
                        // Status skips the nick check. This is safe only because the upstream
                        // (Sunrise `lan/conn.rs`) fixes the connection state at this first
                        // Intention: after intent 1 it never accepts a Login Hello on the
                        // connection. Replacing the upstream requires re-reviewing this path.
                        1 => return Pre::Forward(buf, "status"),
                        2 => login_from = Some(used),
                        _ => return Pre::Close("unsupported intent"),
                    }
                    continue;
                }
            },
            Some(from) => match mc::read_frame(&buf[from..]) {
                Err(_) => return Pre::Close("bad frame"),
                Ok(None) => {}
                Ok(Some((_, body))) => {
                    let Ok(name) = mc::parse_login_hello(&body) else {
                        return Pre::Close("bad login hello");
                    };
                    return if name == nick {
                        Pre::Forward(buf, "login")
                    } else {
                        Pre::NickMismatch
                    };
                }
            },
        }
        // The limit is on the buffer itself: never read past it.
        let room = MAX_PRELOGIN.saturating_sub(buf.len());
        if room == 0 {
            return Pre::Close("prelogin buffer limit");
        }
        let take = room.min(chunk.len());
        match s.read(&mut chunk[..take]).await {
            Ok(0) | Err(_) => return Pre::Close("closed before login"),
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
        }
    }
}

async fn session<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut S,
    state: &GameState,
    nick: &str,
) -> Outcome {
    let pre = match timeout(LOGIN_TIMEOUT, read_prelogin(stream, nick)).await {
        Ok(p) => p,
        Err(_) => return out(CODE_OK, "login timeout"),
    };
    let (buf, kind) = match pre {
        Pre::Forward(b, k) => (b, k),
        Pre::Close(why) => return out(CODE_OK, why),
        Pre::NickMismatch => {
            let _ = timeout(Duration::from_secs(5), async {
                stream.write_all(&mc::login_disconnect(NICK_MISMATCH_TEXT)).await?;
                stream.flush().await?;
                stream.shutdown().await
            })
            .await;
            return out(CODE_OK, "nick mismatch");
        }
    };

    let mut up = match timeout(UPSTREAM_CONNECT_TIMEOUT, TcpStream::connect(state.upstream)).await {
        Ok(Ok(s)) => s,
        _ => return out(CODE_OK, "upstream unreachable"),
    };
    let _ = up.set_nodelay(true);
    if up.write_all(&buf).await.is_err() {
        return out(CODE_OK, "upstream write failed");
    }
    let _ = tokio::io::copy_bidirectional(stream, &mut up).await;
    out(
        CODE_OK,
        match kind {
            "status" => "status closed",
            _ => "login closed",
        },
    )
}

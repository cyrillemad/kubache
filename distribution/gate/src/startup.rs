//! Wiring of the whole gate: one key store, one ticket secret, one replay guard and one
//! channel source shared by the HTTP API and the game entry. `main` calls [`start`] with the
//! real S3 reader; tests call it with an in-memory bucket on ephemeral ports.

use std::net::SocketAddr;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result};
use axum::Router;
use axum::extract::ConnectInfo;
use hyper_util::rt::{TokioIo, TokioTimer};
use hyper_util::service::TowerToHyperService;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Semaphore, oneshot, watch};
use tokio::task::{JoinHandle, JoinSet};
use dist_format::report_token::TokenSigner;
use tokio_rustls::TlsAcceptor;
use tower::ServiceExt;

use crate::api::{ApiState, router};
use crate::config::GateConfig;
use crate::game::{GameState, serve_game};
use crate::keys::KeyStore;
use crate::limits::{DropLog, PerIp};
use crate::ratelimit::RateLimiter;
use crate::source::{ChannelSource, Clock, ObjectReader};
use crate::ticket::{ReplayGuard, TicketSigner};
use crate::tls;

/// Default revocation poll period of the running gate.
pub const REVOKE_POLL: Duration = Duration::from_secs(5);

/// What differs between production and tests.
pub struct Deps {
    pub reader: Arc<dyn ObjectReader>,
    pub clock: Clock,
    pub revoke_poll: Duration,
    pub limits: ApiLimits,
}

/// Bounds on the API listener. Requests are tiny, so every connection is short.
#[derive(Debug, Clone)]
pub struct ApiLimits {
    /// Simultaneous connections; checked before the TLS handshake.
    pub max_connections: usize,
    /// Simultaneous connections from one IP.
    pub max_per_ip: usize,
    /// Time a client has to finish the TLS handshake.
    pub tls_timeout: Duration,
    /// Time a client has to send the request headers.
    pub header_read_timeout: Duration,
    /// Whole connection, handshake included; past it the connection is dropped.
    pub connection_timeout: Duration,
    /// On shutdown, time in-flight requests get to finish before they are aborted.
    pub shutdown_grace: Duration,
}

impl Default for ApiLimits {
    fn default() -> Self {
        ApiLimits {
            max_connections: 256,
            max_per_ip: 8,
            tls_timeout: Duration::from_secs(10),
            header_read_timeout: Duration::from_secs(10),
            connection_timeout: Duration::from_secs(30),
            shutdown_grace: Duration::from_secs(10),
        }
    }
}

/// Creates `data_dir` (0700 on unix) and opens `keys.sqlite` there with 0600.
pub fn open_keys(data_dir: &Path) -> Result<KeyStore> {
    tls::ensure_data_dir(data_dir)?;
    let path = data_dir.join("keys.sqlite");
    tls::precreate_private(&path)?;
    let store = KeyStore::open(&path)?;
    tls::restrict_file(&path)?;
    Ok(store)
}

pub struct Running {
    pub api_addr: SocketAddr,
    pub game_addr: SocketAddr,
    pub cert_sha256: String,
    stop: Option<oneshot::Sender<()>>,
    api: JoinHandle<()>,
    game: JoinHandle<()>,
    shutdown_grace: Duration,
}

impl Running {
    /// Stops accepting: the API lets in-flight requests finish for `shutdown_grace`, then
    /// aborts them; the game listener and the revocation watcher are aborted (live game
    /// connections end with the process). Always returns within about `shutdown_grace`.
    pub async fn shutdown(mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        self.game.abort();
        let _ = self.game.await;
        // The API task enforces the grace itself; this is the backstop.
        let deadline = self.shutdown_grace + Duration::from_secs(1);
        if tokio::time::timeout(deadline, &mut self.api).await.is_err() {
            self.api.abort();
            let _ = (&mut self.api).await;
        }
    }

    /// Completes if either listener stops on its own (an error); never during normal running.
    pub async fn failed(&mut self) {
        tokio::select! {
            _ = &mut self.api => {}
            _ = &mut self.game => {}
        }
    }
}

/// The API port: TLS with the same identity as the game entry (one pin covers both), then
/// HTTP/1.1 into the axum router. Each connection takes a global slot and a per-IP slot
/// before the handshake (a full listener drops the socket at once), and runs under the
/// handshake, header-read and whole-connection timeouts of `limits`. On `stop` the port
/// closes, in-flight requests get `shutdown_grace`, then the rest is aborted.
async fn serve_api(
    listener: TcpListener,
    acceptor: TlsAcceptor,
    router: Router,
    limits: ApiLimits,
    mut stop: oneshot::Receiver<()>,
) {
    let slots = Arc::new(Semaphore::new(limits.max_connections));
    let per_ip = PerIp::new(limits.max_per_ip);
    let drops = DropLog::new("api");
    let (closing_tx, closing) = watch::channel(false);
    let mut conns = JoinSet::new();
    loop {
        tokio::select! {
            _ = &mut stop => break,
            accepted = listener.accept() => match accepted {
                Ok((sock, peer)) => {
                    while conns.try_join_next().is_some() {}
                    let Ok(slot) = slots.clone().try_acquire_owned() else {
                        drops.dropped(peer.ip(), &format!("all {} slots in use", limits.max_connections));
                        continue;
                    };
                    let Some(ip_slot) = per_ip.try_acquire(peer.ip()) else {
                        drops.dropped(peer.ip(), &format!("{} connections from this IP already", limits.max_per_ip));
                        continue;
                    };
                    let conn = serve_api_conn(sock, peer, acceptor.clone(), router.clone(), limits.clone(), closing.clone());
                    conns.spawn(async move {
                        let _slots = (slot, ip_slot);
                        conn.await;
                    });
                }
                Err(e) => {
                    eprintln!("gate: api accept failed: {e}");
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            },
        }
    }
    drop(listener);
    let _ = closing_tx.send(true);
    let drained = tokio::time::timeout(limits.shutdown_grace, async {
        while conns.join_next().await.is_some() {}
    })
    .await;
    if drained.is_err() {
        eprintln!("gate: api shutdown: aborting {} connection(s) after the grace period", conns.len());
        conns.abort_all();
        while conns.join_next().await.is_some() {}
    }
}

async fn serve_api_conn(
    sock: TcpStream,
    peer: SocketAddr,
    acceptor: TlsAcceptor,
    router: Router,
    limits: ApiLimits,
    mut closing: watch::Receiver<bool>,
) {
    let whole = tokio::time::sleep(limits.connection_timeout);
    tokio::pin!(whole);
    let tls = tokio::select! {
        r = tokio::time::timeout(limits.tls_timeout, acceptor.accept(sock)) => match r {
            Ok(Ok(tls)) => tls,
            _ => return,
        },
        _ = closing.wait_for(|c| *c) => return,
    };
    // The rate limiter reads the client address from `ConnectInfo`, as `axum::serve` would set it.
    let svc = tower::service_fn(move |mut req: axum::http::Request<hyper::body::Incoming>| {
        req.extensions_mut().insert(ConnectInfo(peer));
        router.clone().oneshot(req)
    });
    let mut http = hyper::server::conn::http1::Builder::new();
    http.timer(TokioTimer::new()).header_read_timeout(limits.header_read_timeout).keep_alive(false);
    let conn = http.serve_connection(TokioIo::new(tls), TowerToHyperService::new(svc));
    tokio::pin!(conn);
    let mut graceful = false;
    loop {
        tokio::select! {
            _ = conn.as_mut() => return,
            _ = &mut whole => return,
            _ = closing.wait_for(|c| *c), if !graceful => {
                // Finish the request in flight, then close; `serve_api` aborts us after the grace.
                graceful = true;
                conn.as_mut().graceful_shutdown();
            }
        }
    }
}

pub async fn start(cfg: GateConfig, deps: Deps) -> Result<Running> {
    let owner_keys = cfg.owner_keys()?;
    let identity = tls::load_or_create_identity(&cfg.data_dir)?;
    let secret = tls::load_or_create_ticket_secret(&cfg.data_dir)?;
    let report_secret = tls::load_or_create_report_key(&cfg.data_dir)?;
    let acceptor = tls::acceptor(&identity)?;
    let keys = Arc::new(Mutex::new(open_keys(&cfg.data_dir)?));

    let source = Arc::new(ChannelSource::new(
        deps.reader,
        cfg.channel.clone(),
        owner_keys,
        deps.clock.clone(),
    ));
    let api_state = Arc::new(ApiState {
        keys: keys.clone(),
        source: source.clone(),
        signer: TicketSigner::new(secret),
        report_signer: TokenSigner::new(report_secret),
        limiter: RateLimiter::new(),
        clock: deps.clock.clone(),
        presign_ttl: Duration::from_secs(cfg.presign_ttl_secs),
    });
    let game_state = Arc::new(GameState::new(
        keys,
        source,
        TicketSigner::new(secret),
        ReplayGuard::new(),
        deps.clock,
        cfg.upstream,
        deps.revoke_poll,
    ));

    let api_listener = TcpListener::bind(cfg.api_listen)
        .await
        .with_context(|| format!("cannot listen on api_listen {}", cfg.api_listen))?;
    let game_listener = TcpListener::bind(cfg.game_listen)
        .await
        .with_context(|| format!("cannot listen on game_listen {}", cfg.game_listen))?;
    let api_addr = api_listener.local_addr()?;
    let game_addr = game_listener.local_addr()?;

    let (stop, stopped) = oneshot::channel::<()>();
    let shutdown_grace = deps.limits.shutdown_grace;
    let api = tokio::spawn(serve_api(api_listener, acceptor.clone(), router(api_state), deps.limits, stopped));
    let game = tokio::spawn(serve_game(game_listener, acceptor, game_state));

    Ok(Running {
        api_addr,
        game_addr,
        cert_sha256: identity.cert_sha256,
        stop: Some(stop),
        api,
        game,
        shutdown_grace,
    })
}

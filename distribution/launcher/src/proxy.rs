//! Local proxy the game connects to. Every incoming TCP connection gets its own ticket and its
//! own pinned TLS connection to the gate (a status ping and a reconnect are separate
//! connections). Nothing is read from the game socket until the gate answers code 0: the gate
//! does not drain client bytes after a rejection, and a reset could drop the code byte.

use crate::api::{ApiError, TicketSource};
use crate::pin;
use anyhow::{Context, Result};
use dist_format::api::TicketRequest;
use rustls::pki_types::ServerName;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt, copy_bidirectional};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio::task::{JoinHandle, JoinSet};
use tokio::time::timeout;
use tokio_rustls::TlsConnector;

const GATE_TIMEOUT: Duration = Duration::from_secs(10);
const MAGIC: &[u8; 4] = b"KBG1";
const FALLBACK_NAME: &str = "kubache-gate";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProxyEvent {
    /// The gate refused the ticket with this code.
    Rejected(u8),
    TicketFailed(ApiError),
    GateUnreachable,
}

pub struct ProxyHandle {
    accept: JoinHandle<()>,
}

impl ProxyHandle {
    /// Stops accepting and aborts connections in flight.
    pub fn stop(&self) {
        self.accept.abort();
    }
}

impl Drop for ProxyHandle {
    fn drop(&mut self) {
        self.accept.abort();
    }
}

/// Listens on `127.0.0.1:0`. Events are sent with `try_send`: a slow UI never blocks the proxy
/// (an event is dropped when the channel is full).
pub async fn start_proxy<T: TicketSource + 'static>(
    client: Arc<T>,
    ticket_req: TicketRequest,
    events: mpsc::Sender<ProxyEvent>,
) -> Result<(u16, ProxyHandle)> {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.context("binding the local proxy")?;
    let port = listener.local_addr()?.port();
    let accept = tokio::spawn(async move {
        // Dropping the set (when this task is aborted) aborts every connection task.
        let mut conns = JoinSet::new();
        loop {
            tokio::select! {
                r = listener.accept() => match r {
                    Ok((sock, _)) => {
                        let client = client.clone();
                        let req = ticket_req.clone();
                        let events = events.clone();
                        conns.spawn(async move {
                            if let Some(ev) = handle(client, req, sock).await
                                && events.try_send(ev.clone()).is_err()
                            {
                                eprintln!("proxy: event dropped: {ev:?}");
                            }
                        });
                    }
                    Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
                },
                Some(_) = conns.join_next(), if !conns.is_empty() => {}
            }
        }
    });
    Ok((port, ProxyHandle { accept }))
}

/// Serves one game connection; returns the event to report, if any. The game socket is closed
/// on every path (dropped on return).
async fn handle<T: TicketSource>(
    client: Arc<T>,
    req: TicketRequest,
    mut game: TcpStream,
) -> Option<ProxyEvent> {
    let ticket = match client.ticket(req).await {
        Ok(t) => t,
        Err(e) => return Some(ProxyEvent::TicketFailed(e)),
    };
    let (addr, pin_hex) = client.game_addr();
    let mut tls = match timeout(GATE_TIMEOUT, connect_gate(&addr, &pin_hex)).await {
        Ok(Ok(s)) => s,
        _ => return Some(ProxyEvent::GateUnreachable),
    };
    let bytes = ticket.as_bytes();
    let Ok(len) = u16::try_from(bytes.len()) else { return Some(ProxyEvent::GateUnreachable) };
    let mut pre = Vec::with_capacity(6 + bytes.len());
    pre.extend_from_slice(MAGIC);
    pre.extend_from_slice(&len.to_be_bytes());
    pre.extend_from_slice(bytes);
    let code = timeout(GATE_TIMEOUT, async {
        tls.write_all(&pre).await?;
        tls.flush().await?;
        tls.read_u8().await
    })
    .await;
    match code {
        Ok(Ok(0)) => {}
        Ok(Ok(c)) => return Some(ProxyEvent::Rejected(c)),
        _ => return Some(ProxyEvent::GateUnreachable),
    }
    let _ = copy_bidirectional(&mut game, &mut tls).await;
    None
}

async fn connect_gate(
    addr: &str,
    pin_hex: &str,
) -> std::io::Result<tokio_rustls::client::TlsStream<TcpStream>> {
    let host = addr.rsplit_once(':').map_or(addr, |(h, _)| h);
    let host = host.trim_start_matches('[').trim_end_matches(']');
    let name = ServerName::try_from(host.to_string())
        .unwrap_or_else(|_| ServerName::try_from(FALLBACK_NAME).expect("valid fixed name"));
    let tcp = TcpStream::connect(addr).await?;
    tcp.set_nodelay(true).ok();
    TlsConnector::from(pin::client_config(pin_hex)).connect(name, tcp).await
}

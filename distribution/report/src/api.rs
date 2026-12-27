//! `POST /v1/report`: checks the token, the size, the format and the limits, then keeps the
//! report. The token is checked first, from the headers: a refused sender's body is never read.

use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Bytes;
use axum::extract::{ConnectInfo, DefaultBodyLimit, FromRequest, Request, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use dist_format::report_token::{self, GateKey, TokenClaims};
use sunrise_bug_report::{Accepted, BODY_LIMIT, BugReport, Refusal, error};

use crate::limit::{Limiter, Limits, Sender};
use crate::store::{Store, Stored};

/// The refusal when the database holds [`Limits::max_storage`] already (HTTP 503). A game
/// shows any code it does not know as "not sent, try later".
pub const STORAGE_FULL: &str = "storage_full";

/// The refusal of a token that is forged, altered or expired (HTTP 401).
pub const BAD_TOKEN: &str = "bad_token";
/// The refusal of a report without a token when they are required (HTTP 403).
pub const UPDATE_REQUIRED: &str = "update_required";
/// The refusal of a blocked tester's report (HTTP 403).
pub const BLOCKED: &str = "blocked";

/// Unix seconds now; tests turn it.
pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

pub struct AppState {
    pub store: Mutex<Store>,
    pub limiter: Limiter,
    pub limits: Limits,
    /// The gates whose tokens count. None: tokens are not looked at and limits go by address.
    pub gate_keys: Vec<GateKey>,
    /// Take no report without a token.
    pub require_token: bool,
    pub clock: Clock,
}

pub fn router(state: Arc<AppState>) -> Router {
    Router::new()
        .route(
            "/v1/report",
            post(report).layer(DefaultBodyLimit::max(BODY_LIMIT)),
        )
        .with_state(state)
}

/// A refusal: its status and its JSON.
struct Fail(StatusCode, Refusal);

impl Fail {
    fn new(status: StatusCode, code: &str) -> Self {
        Fail(
            status,
            Refusal {
                error: code.to_owned(),
                retry_after: None,
            },
        )
    }
}

impl IntoResponse for Fail {
    fn into_response(self) -> Response {
        (self.0, axum::Json(self.1)).into_response()
    }
}

/// The client's address: the socket's, or, when the socket is this machine's own (the reverse
/// proxy), the last address the proxy put in `X-Forwarded-For`. A client can write that header
/// too, but only the proxy's own last entry is read, and only from a loopback peer.
pub fn client_ip(peer: SocketAddr, headers: &HeaderMap) -> IpAddr {
    if !peer.ip().is_loopback() {
        return peer.ip();
    }
    headers
        .get_all("x-forwarded-for")
        .iter()
        .next_back()
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.rsplit(',').next())
        .and_then(|v| v.trim().parse::<IpAddr>().ok())
        .unwrap_or(peer.ip())
}

/// A header's text, short and printable, or none.
fn header(headers: &HeaderMap, name: &str) -> Option<String> {
    let v = headers.get(name)?.to_str().ok()?.trim();
    (!v.is_empty()).then(|| crate::printable(v, 200))
}

fn system_value(system: &[(String, String)], name: &str) -> Option<String> {
    system
        .iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.clone())
}

/// Who vouches for the sender: the claims of the token, or `None` for a report without one.
fn token_claims(
    st: &AppState,
    headers: &HeaderMap,
    now: i64,
) -> Result<Option<TokenClaims>, Fail> {
    if st.gate_keys.is_empty() {
        return Ok(None);
    }
    let Some(value) = headers.get("authorization") else {
        if st.require_token {
            return Err(Fail::new(StatusCode::FORBIDDEN, UPDATE_REQUIRED));
        }
        return Ok(None);
    };
    value
        .to_str()
        .ok()
        .and_then(|v| v.strip_prefix("Bearer "))
        .and_then(|t| report_token::verify(t.trim(), &st.gate_keys, now).ok())
        .map(Some)
        .ok_or_else(|| Fail::new(StatusCode::UNAUTHORIZED, BAD_TOKEN))
}

/// Runs `f` on the store off the async threads.
async fn with_store<T: Send + 'static>(
    st: &Arc<AppState>,
    f: impl FnOnce(&mut Store) -> anyhow::Result<T> + Send + 'static,
) -> anyhow::Result<T> {
    let st = st.clone();
    tokio::task::spawn_blocking(move || f(&mut st.store.lock().unwrap_or_else(|e| e.into_inner())))
        .await?
}

fn internal(e: &anyhow::Error) -> Fail {
    eprintln!("kubache-report: report not kept: {e:#}");
    Fail::new(StatusCode::INTERNAL_SERVER_ERROR, "internal")
}

async fn report(
    State(st): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    request: Request,
) -> Result<axum::Json<Accepted>, Fail> {
    let now = (st.clock)();
    let verified_nick = token_claims(&st, &headers, now)?.map(|c| c.nick);
    if let Some(nick) = verified_nick.clone()
        && with_store(&st, move |s| s.is_blocked(&nick))
            .await
            .map_err(|e| internal(&e))?
    {
        return Err(Fail::new(StatusCode::FORBIDDEN, BLOCKED));
    }
    let body = Bytes::from_request(request, &()).await.map_err(|e| {
        if e.status() == StatusCode::PAYLOAD_TOO_LARGE {
            Fail::new(StatusCode::PAYLOAD_TOO_LARGE, error::TOO_LARGE)
        } else {
            Fail::new(StatusCode::BAD_REQUEST, error::BAD_REQUEST)
        }
    })?;
    let report: BugReport = serde_json::from_slice(&body)
        .map_err(|_| Fail::new(StatusCode::BAD_REQUEST, error::BAD_REQUEST))?;
    report
        .check()
        .map_err(|code| Fail::new(StatusCode::BAD_REQUEST, code))?;
    let ip = client_ip(peer, &headers);
    let who = match &verified_nick {
        Some(nick) => Sender::Tester(nick.to_lowercase()),
        None if st.gate_keys.is_empty() => Sender::Address(ip),
        None => Sender::Unsigned(ip),
    };
    st.limiter.take(st.limits, who, now).map_err(|retry| {
        Fail(
            StatusCode::TOO_MANY_REQUESTS,
            Refusal {
                error: error::RATE_LIMITED.to_owned(),
                retry_after: Some(retry),
            },
        )
    })?;
    let stored = Stored {
        id: crate::new_id(now),
        received: now,
        format: report.format,
        ip: ip.to_string(),
        user_agent: header(&headers, "user-agent"),
        accept_language: header(&headers, "accept-language"),
        verified_nick,
        os: system_value(&report.system, "Operating System"),
        gpu: system_value(&report.system, "Graphics Adapter"),
        name: report.name,
        version: report.version,
        channel: report.channel,
        server: report.server,
        sent_at: i64::try_from(report.sent_at).unwrap_or(i64::MAX),
        happened: report.happened,
        // User folders are kept without the account's name, by their shape (the player's own
        // home is not known here), even from a game that sent them (an old or a changed one).
        system: report
            .system
            .into_iter()
            .map(|(k, v)| (k, sunrise_bug_report::hide_home(&v, None)))
            .collect(),
        status: "new".to_owned(),
        note: None,
        // Chat is never kept either.
        log: sunrise_bug_report::hide_home(&sunrise_bug_report::without_chat(&report.log), None),
    };
    let id = stored.id.clone();
    let max = st.limits.max_storage;
    // `Ok(false)`: the database is full.
    let saved = with_store(&st, move |store| {
        if store.used_bytes()? >= max {
            return Ok(false);
        }
        store.insert(&stored)?;
        Ok(true)
    })
    .await;
    match saved {
        Ok(true) => {
            eprintln!("kubache-report: report {id}");
            Ok(axum::Json(Accepted { id }))
        }
        Ok(false) => {
            if st.limiter.say_full(now) {
                eprintln!(
                    "kubache-report: the database holds {max} bytes or more: reports are refused \
                     until some are deleted (kubache-report delete)"
                );
            }
            Err(Fail::new(StatusCode::SERVICE_UNAVAILABLE, STORAGE_FULL))
        }
        Err(e) => Err(internal(&e)),
    }
}

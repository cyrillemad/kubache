//! HTTP API: `POST /v1/session`, `POST /v1/ticket`.
//!
//! Key state is never cached: every request re-queries the key database, so a CLI
//! `key revoke` takes effect on the next request. `KeyStore` holds a rusqlite connection
//! (`!Sync`), so it lives in an `Arc<Mutex<_>>` and is only touched inside
//! `tokio::task::spawn_blocking`.

use std::collections::BTreeMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::body::Bytes;
use axum::extract::{ConnectInfo, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use dist_format::api::{
    ApiError, ApiErrorCode, LauncherInfo, ManifestLink, SessionRequest, SessionResponse, TicketRequest,
    TicketResponse,
};
use dist_format::report_token::TokenSigner;
use dist_format::{Platform, s3_keys, tester_key};
use serde::de::DeserializeOwned;

use crate::keys::{KeyRow, KeyStore};
use crate::ratelimit::RateLimiter;
use crate::source::{ChannelSource, Clock, Current};
use crate::ticket::TicketSigner;

pub struct ApiState {
    pub keys: Arc<Mutex<KeyStore>>,
    pub source: Arc<ChannelSource>,
    pub signer: TicketSigner,
    /// Signs the bug report tokens; the report receiver holds its public key.
    pub report_signer: TokenSigner,
    pub limiter: RateLimiter,
    pub clock: Clock,
    pub presign_ttl: Duration,
}

/// Serve with `into_make_service_with_connect_info::<SocketAddr>()` (the rate limiter needs
/// the client address); tests use `MockConnectInfo`.
pub fn router(state: Arc<ApiState>) -> Router {
    Router::new()
        .route("/v1/session", post(session))
        .route("/v1/ticket", post(ticket))
        .with_state(state)
}

struct Fail(ApiErrorCode, Option<u64>);

impl From<ApiErrorCode> for Fail {
    fn from(c: ApiErrorCode) -> Self {
        Fail(c, None)
    }
}

impl IntoResponse for Fail {
    fn into_response(self) -> Response {
        let status = StatusCode::from_u16(self.0.http_status()).expect("valid status");
        let body = ApiError { error: self.0, retry_after: self.1 };
        (status, axum::Json(body)).into_response()
    }
}

fn parse_body<T: DeserializeOwned>(body: &Bytes) -> Result<T, Fail> {
    serde_json::from_slice(body).map_err(|_| ApiErrorCode::BadRequest.into())
}

fn parse_platform(s: &str) -> Result<Platform, Fail> {
    Platform::ALL
        .into_iter()
        .find(|p| p.as_str() == s)
        .ok_or_else(|| ApiErrorCode::BadRequest.into())
}

/// Internal failures look like "no build" to clients; details go to the log (no secrets).
fn internal(e: &dyn std::fmt::Display) -> Fail {
    eprintln!("gate: internal error: {e}");
    ApiErrorCode::NoBuild.into()
}

/// Rate limit, key lookup (fresh from the DB), revocation check. Returns the key row.
async fn authenticate(st: &Arc<ApiState>, ip: IpAddr, key: &str) -> Result<KeyRow, Fail> {
    let now = (st.clock)();
    if let Err(retry) = st.limiter.check(ip, now) {
        return Err(Fail(ApiErrorCode::RateLimited, Some(retry)));
    }
    let row = match tester_key::normalize(key) {
        Err(_) => None,
        Ok(k) => {
            let hash = tester_key::hash(&k);
            let keys = st.keys.clone();
            tokio::task::spawn_blocking(move || {
                keys.lock().unwrap_or_else(|e| e.into_inner()).lookup(&hash)
            })
            .await
            .map_err(|e| internal(&e))?
            .map_err(|e| internal(&e))?
        }
    };
    let Some(row) = row else {
        st.limiter.fail(ip, now);
        return Err(ApiErrorCode::UnknownKey.into());
    };
    if row.revoked.is_some() {
        return Err(ApiErrorCode::Revoked.into());
    }
    st.limiter.success(ip);
    Ok(row)
}

async fn current(st: &Arc<ApiState>, platform: Platform) -> Result<Current, Fail> {
    match st.source.current(platform).await {
        Ok(Some(c)) => Ok(c),
        Ok(None) => Err(ApiErrorCode::NoBuild.into()),
        Err(e) => Err(internal(&e)),
    }
}

async fn touch(st: &Arc<ApiState>, nick: String) {
    let keys = st.keys.clone();
    let now = (st.clock)();
    let r = tokio::task::spawn_blocking(move || {
        keys.lock().unwrap_or_else(|e| e.into_inner()).touch(&nick, now)
    })
    .await;
    if !matches!(r, Ok(Ok(()))) {
        eprintln!("gate: could not record last_seen");
    }
}

async fn session(
    State(st): State<Arc<ApiState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    body: Bytes,
) -> Result<axum::Json<SessionResponse>, Fail> {
    let req: SessionRequest = parse_body(&body)?;
    let platform = parse_platform(&req.platform)?;
    let row = authenticate(&st, addr.ip(), &req.key).await?;
    let cur = current(&st, platform).await?;

    let reader = st.source.reader();
    let packs: BTreeMap<String, String> = cur
        .manifest
        .packs
        .iter()
        .map(|p| (p.id.clone(), reader.presign_get(&s3_keys::pack(&p.id), st.presign_ttl)))
        .collect();

    let launcher = match st.source.latest().await {
        Ok(Some((signed, rel))) => rel.files.get(&platform).map(|f| LauncherInfo {
            url: reader.presign_get(&f.key, st.presign_ttl),
            release: signed,
        }),
        Ok(None) => None,
        Err(e) => {
            eprintln!("gate: launcher release unavailable: {e}");
            None
        }
    };

    // A link, not the manifest: a big build's manifest is megabytes, and a slow line must
    // still finish the session within the API deadlines.
    let manifest = ManifestLink {
        url: reader.presign_get(&cur.manifest_key, st.presign_ttl),
        size: cur.manifest_size,
        sha256: cur.manifest_sha256,
    };

    touch(&st, row.nick.clone()).await;
    let report_token = st.report_signer.issue(&row.nick, &cur.build, (st.clock)());
    Ok(axum::Json(SessionResponse {
        nick: row.nick,
        build: cur.build,
        manifest,
        packs,
        launcher,
        report_token: Some(report_token),
    }))
}

async fn ticket(
    State(st): State<Arc<ApiState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    body: Bytes,
) -> Result<axum::Json<TicketResponse>, Fail> {
    let req: TicketRequest = parse_body(&body)?;
    let platform = parse_platform(&req.platform)?;
    let row = authenticate(&st, addr.ip(), &req.key).await?;
    let cur = current(&st, platform).await?;
    if req.installed_build != cur.build {
        return Err(ApiErrorCode::OutdatedBuild.into());
    }
    let ticket = st.signer.issue(&row.nick, &cur.build, platform, (st.clock)());
    touch(&st, row.nick).await;
    Ok(axum::Json(TicketResponse { ticket }))
}

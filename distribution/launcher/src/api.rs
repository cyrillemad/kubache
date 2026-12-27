//! Client of the gate's HTTP API: certificate pinning, fallback across gates, signed
//! `gates.json`, error mapping, and signature checks on everything the gate returns.
//!
//! The session answer links to the signed manifest instead of carrying it (a big build's
//! manifest is megabytes; the API call has a short total timeout). The manifest is downloaded
//! through the update `Fetcher` (retries, stall timeout, no total cap), size-capped, and
//! trusted only for its owner signature. A verified manifest is kept and reused while sessions
//! keep naming the same object, so a session renewal does not download it again.
//!
//! Fallback rule: only transport failures (connect, TLS/pin mismatch, timeout) move on to the
//! next gate. Any HTTP response is final for the call. Errors never carry the tester key or
//! presigned URLs.

use crate::baked::Baked;
use crate::paths::DataDirs;
use crate::pin;
use crate::update::{Fetcher, LocalIo, TooLarge};
use dist_format::report_token::ReportToken;
use dist_format::api::{
    ApiError as WireError, ApiErrorCode, MANIFEST_LIMIT, ManifestLink, SessionRequest,
    SessionResponse, TicketRequest, TicketResponse,
};
use dist_format::{GateAddr, Gates, LauncherRelease, Manifest, OwnerKey, Platform, Signed, sha256_hex};
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
/// Cap for the `gates_url` document.
const GATES_DOC_LIMIT: usize = 64 * 1024;
/// Cap for gate API responses. A session carries a link to the manifest, not the manifest:
/// its size grows only with the number of packs (one presigned URL each).
const API_BODY_LIMIT: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ApiError {
    #[error("unknown tester key")]
    UnknownKey,
    #[error("tester key revoked")]
    Revoked,
    #[error("rate limited, retry in {0} s")]
    RateLimited(u64),
    #[error("installed build is outdated")]
    OutdatedBuild,
    #[error("no build is published")]
    NoBuild,
    #[error("gate unreachable")]
    Unreachable,
    #[error("protocol error: {0}")]
    Protocol(String),
}

/// A session answer whose manifest and release signatures were checked.
#[derive(Debug, Clone)]
pub struct VerifiedSession {
    pub nick: String,
    pub build: String,
    /// Downloaded from the session's link (or held from an earlier session of the same object)
    /// and verified: owner signature, `validate()`, build and platform.
    pub manifest: Arc<Manifest>,
    /// Hex sha256 of the signed manifest object the manifest came from.
    pub manifest_sha256: String,
    /// Pack id -> presigned URL; contains every pack of the manifest.
    pub packs: HashMap<String, String>,
    /// Verified release plus the URL of the launcher file for the requested platform.
    pub launcher: Option<(LauncherRelease, String)>,
    /// For the game's bug reports; none from an older gate, or when it is not plain text.
    pub report_token: Option<ReportToken>,
}

/// The last manifest this client downloaded and verified, with the object it came from.
struct Held {
    build: String,
    platform: Platform,
    size: u64,
    sha256: String,
    manifest: Arc<Manifest>,
}

pub struct GateClient {
    owner_keys: Vec<OwnerKey>,
    gates_url: String,
    cache_file: PathBuf,
    /// Where the manifest is downloaded to; removed right after reading.
    manifest_scratch: PathBuf,
    connect_timeout: Duration,
    request_timeout: Duration,
    state: Mutex<State>,
    held: Mutex<Option<Held>>,
}

struct State {
    /// Gates in trial order; a gate that answers moves to the front.
    order: Vec<GateAddr>,
    /// The gate behind the last fully successful call.
    good: Option<GateAddr>,
    /// What the cache file currently holds.
    cached: Option<GateAddr>,
}

fn protocol(msg: impl Into<String>) -> ApiError {
    ApiError::Protocol(msg.into())
}

impl GateClient {
    pub fn connect(baked: &Baked, dirs: &DataDirs) -> GateClient {
        let cached = read_cache(&dirs.gate_cache_file);
        let mut initial = Vec::new();
        if let Some(g) = &cached {
            initial.push(g.clone());
        }
        for g in &baked.gates {
            if !initial.contains(g) {
                initial.push(g.clone());
            }
        }
        GateClient {
            owner_keys: baked.owner_keys.clone(),
            gates_url: baked.gates_url.clone(),
            cache_file: dirs.gate_cache_file.clone(),
            manifest_scratch: dirs.root.join("manifest.download"),
            connect_timeout: CONNECT_TIMEOUT,
            request_timeout: REQUEST_TIMEOUT,
            state: Mutex::new(State { order: initial, good: None, cached }),
            held: Mutex::new(None),
        }
    }

    /// Shorter timeouts, for tests with hanging gates.
    #[doc(hidden)]
    pub fn with_timeouts(mut self, connect: Duration, request: Duration) -> Self {
        self.connect_timeout = connect;
        self.request_timeout = request;
        self
    }

    /// Asks the gate for a session, then gets the manifest it links to with `fetcher` (no
    /// total time cap, unlike the API call) unless the same object was verified before, and
    /// checks everything against the owner keys.
    pub async fn session(&self, req: SessionRequest, fetcher: &dyn Fetcher) -> Result<VerifiedSession, ApiError> {
        let platform: Platform = serde_json::from_value(serde_json::Value::String(req.platform.clone()))
            .map_err(|_| protocol("unknown platform"))?;
        let (resp, gate): (SessionResponse, _) = self.call("/v1/session", &req).await?;
        let session = self.verify_session(resp, platform, fetcher).await?;
        self.succeeded(&gate);
        Ok(session)
    }

    pub async fn ticket(&self, req: TicketRequest) -> Result<String, ApiError> {
        let (resp, gate): (TicketResponse, _) = self.call("/v1/ticket", &req).await?;
        self.succeeded(&gate);
        Ok(resp.ticket)
    }

    /// `host:game_port` and certificate pin of the gate that answered the last successful call
    /// (before any call: the first candidate, or empty strings when there is none).
    pub fn game_addr(&self) -> (String, String) {
        let st = self.state.lock().unwrap();
        match st.good.clone().or_else(|| st.order.first().cloned()) {
            Some(g) => (g.game, g.cert_sha256),
            None => (String::new(), String::new()),
        }
    }

    /// The verified manifest `link` points to: the held one when the link names the same
    /// object of the same build, otherwise downloaded (at most `link.size` bytes, never over
    /// `MANIFEST_LIMIT`) and checked. Only the owner signature vouches for the content; size
    /// and hash from the gate only have to agree with the bytes.
    async fn manifest(
        &self,
        link: &ManifestLink,
        build: &str,
        platform: Platform,
        fetcher: &dyn Fetcher,
    ) -> Result<Arc<Manifest>, ApiError> {
        if let Some(h) = &*self.held.lock().unwrap()
            && h.build == build
            && h.platform == platform
            && h.size == link.size
            && h.sha256 == link.sha256
        {
            return Ok(h.manifest.clone());
        }
        if link.size > MANIFEST_LIMIT {
            return Err(protocol(format!("manifest of {} bytes is over the limit", link.size)));
        }
        let scratch = &self.manifest_scratch;
        let bytes = match fetcher.fetch_limited(&link.url, scratch, link.size, &|_| {}).await {
            Ok(()) => std::fs::read(scratch).map_err(|e| anyhow::Error::new(LocalIo(format!("reading: {e}")))),
            Err(e) => Err(e),
        };
        let _ = std::fs::remove_file(scratch);
        let bytes = bytes.map_err(|e| {
            if e.downcast_ref::<TooLarge>().is_some() {
                protocol("manifest is larger than announced")
            } else if let Some(l) = e.downcast_ref::<LocalIo>() {
                protocol(format!("manifest download: {}", l.0))
            } else {
                // Fetcher errors never carry the URL.
                eprintln!("api: manifest download failed: {e:#}");
                ApiError::Unreachable
            }
        })?;
        if bytes.len() as u64 != link.size {
            return Err(protocol("manifest size differs from the announced size"));
        }
        let sha256 = sha256_hex(&bytes);
        if sha256 != link.sha256 {
            return Err(protocol("manifest hash differs from the announced hash"));
        }
        let signed: Signed =
            serde_json::from_slice(&bytes).map_err(|_| protocol("manifest is not a signed document"))?;
        let manifest: Manifest =
            signed.verify(&self.owner_keys).map_err(|e| protocol(format!("manifest: {e}")))?;
        manifest.validate().map_err(|e| protocol(format!("manifest: {e}")))?;
        if manifest.platform != platform {
            return Err(protocol("manifest is for another platform"));
        }
        if manifest.build != build {
            return Err(protocol("manifest build differs from the announced build"));
        }
        let manifest = Arc::new(manifest);
        *self.held.lock().unwrap() = Some(Held {
            build: build.to_string(),
            platform,
            size: link.size,
            sha256,
            manifest: manifest.clone(),
        });
        Ok(manifest)
    }

    async fn verify_session(
        &self,
        resp: SessionResponse,
        platform: Platform,
        fetcher: &dyn Fetcher,
    ) -> Result<VerifiedSession, ApiError> {
        let manifest = self.manifest(&resp.manifest, &resp.build, platform, fetcher).await?;
        if let Some(p) = manifest.packs.iter().find(|p| !resp.packs.contains_key(&p.id)) {
            return Err(protocol(format!("no download url for pack {}", p.id)));
        }
        let launcher = match resp.launcher {
            None => None,
            Some(info) => {
                let release: LauncherRelease = info
                    .release
                    .verify(&self.owner_keys)
                    .map_err(|e| protocol(format!("launcher release: {e}")))?;
                if release.format != 1 {
                    return Err(protocol("unsupported launcher release format"));
                }
                if !release.files.contains_key(&platform) {
                    return Err(protocol("launcher release has no file for this platform"));
                }
                Some((release, info.url))
            }
        };
        Ok(VerifiedSession {
            nick: resp.nick,
            build: resp.build,
            manifest,
            manifest_sha256: resp.manifest.sha256,
            packs: resp.packs.into_iter().collect(),
            launcher,
            report_token: resp.report_token.filter(ReportToken::is_plain),
        })
    }

    /// A fully successful call through `gate`: remember it and keep the cache file in step.
    fn succeeded(&self, gate: &GateAddr) {
        let mut st = self.state.lock().unwrap();
        st.good = Some(gate.clone());
        if st.cached.as_ref() != Some(gate) && write_cache(&self.cache_file, gate).is_ok() {
            st.cached = Some(gate.clone());
        }
    }

    /// The gate answered (any HTTP status): try it first from now on.
    fn answered(&self, gate: &GateAddr) {
        let mut st = self.state.lock().unwrap();
        st.order.retain(|g| g != gate);
        st.order.insert(0, gate.clone());
    }

    /// POST `body` to `path`, trying the gates in order; see the module docs for the rule.
    /// On success also returns the gate that answered.
    async fn call<B: Serialize, R: DeserializeOwned>(
        &self,
        path: &str,
        body: &B,
    ) -> Result<(R, GateAddr), ApiError> {
        let payload = serde_json::to_vec(body).map_err(|_| protocol("cannot encode request"))?;
        let order = self.state.lock().unwrap().order.clone();
        for g in &order {
            if let Some(r) = self.try_gate(g, path, &payload).await {
                self.answered(g);
                return r.map(|v| (v, g.clone()));
            }
        }
        // Nobody answered: ask the signed gates document and merge it into the order.
        for g in self.fetch_gates_doc().await {
            if order.contains(&g) {
                continue;
            }
            self.state.lock().unwrap().order.push(g.clone());
            if let Some(r) = self.try_gate(&g, path, &payload).await {
                self.answered(&g);
                return r.map(|v| (v, g));
            }
        }
        Err(ApiError::Unreachable)
    }

    /// `None`: transport failure, try the next gate. `Some`: the gate answered; final result.
    async fn try_gate<R: DeserializeOwned>(
        &self,
        gate: &GateAddr,
        path: &str,
        payload: &[u8],
    ) -> Option<Result<R, ApiError>> {
        let pin = pin::normalize_pin(&gate.cert_sha256)?;
        let client = reqwest::Client::builder()
            .use_preconfigured_tls((*pin::client_config(&pin)).clone())
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(self.connect_timeout)
            .timeout(self.request_timeout)
            .build()
            .ok()?;
        let url = format!("https://{}{}", gate.api, path);
        let resp = client
            .post(url)
            .header("content-type", "application/json")
            .body(payload.to_vec())
            .send()
            .await
            .map_err(|e| e.without_url())
            .ok()?;
        let status = resp.status().as_u16();
        let body = match read_capped(resp, API_BODY_LIMIT).await {
            Ok(b) => b,
            Err(msg) => return Some(Err(protocol(msg))),
        };
        Some(map_response(status, &body))
    }

    /// Verified gates from `gates_url`; empty on any failure.
    async fn fetch_gates_doc(&self) -> Vec<GateAddr> {
        if self.gates_url.is_empty() {
            return vec![];
        }
        let local = ["http://127.0.0.1", "http://localhost"]
            .iter()
            .any(|p| self.gates_url.starts_with(p));
        let Ok(client) = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .https_only(!local)
            .connect_timeout(self.connect_timeout)
            .timeout(self.request_timeout)
            .build()
        else {
            return vec![];
        };
        let Ok(resp) = client.get(&self.gates_url).send().await else { return vec![] };
        if !resp.status().is_success() {
            return vec![];
        }
        let Ok(body) = read_capped(resp, GATES_DOC_LIMIT).await else { return vec![] };
        let Ok(signed) = serde_json::from_slice::<Signed>(&body) else { return vec![] };
        match signed.verify::<Gates>(&self.owner_keys) {
            Ok(doc) if doc.format == 1 => doc.gates,
            _ => vec![],
        }
    }
}

fn map_response<R: DeserializeOwned>(status: u16, body: &[u8]) -> Result<R, ApiError> {
    if status == 200 {
        return serde_json::from_slice(body).map_err(|_| protocol("unparseable response body"));
    }
    let wire: WireError =
        serde_json::from_slice(body).map_err(|_| protocol(format!("http {status}")))?;
    if wire.error.http_status() != status {
        return Err(protocol(format!("http {status} does not match the error code")));
    }
    Err(match wire.error {
        ApiErrorCode::UnknownKey => ApiError::UnknownKey,
        ApiErrorCode::Revoked => ApiError::Revoked,
        ApiErrorCode::RateLimited => ApiError::RateLimited(wire.retry_after.unwrap_or(0)),
        ApiErrorCode::OutdatedBuild => ApiError::OutdatedBuild,
        ApiErrorCode::NoBuild => ApiError::NoBuild,
        ApiErrorCode::BadRequest => protocol("gate rejected the request as malformed"),
    })
}

/// Reads the body in chunks; fails past `limit` bytes. The message never contains a URL.
async fn read_capped(mut resp: reqwest::Response, limit: usize) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    loop {
        match resp.chunk().await {
            Ok(Some(c)) => {
                if out.len() + c.len() > limit {
                    return Err("response too large".into());
                }
                out.extend_from_slice(&c);
            }
            Ok(None) => return Ok(out),
            Err(e) => return Err(format!("reading response: {}", e.without_url())),
        }
    }
}

/// The cache holds one plain `GateAddr` JSON; anything unreadable counts as absent.
fn read_cache(path: &Path) -> Option<GateAddr> {
    let bytes = std::fs::read(path).ok()?;
    let g: GateAddr = serde_json::from_slice(&bytes).ok()?;
    pin::normalize_pin(&g.cert_sha256).is_some().then_some(g)
}

/// Atomic: temp file next to the target, then rename over it.
fn write_cache(path: &Path, gate: &GateAddr) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut tmp_name = path.file_name().unwrap_or_default().to_os_string();
    tmp_name.push(format!(".tmp{}", std::process::id()));
    let tmp = path.with_file_name(tmp_name);
    let json = serde_json::to_vec_pretty(gate).map_err(std::io::Error::other)?;
    std::fs::write(&tmp, json)?;
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// What the local proxy needs from the gate client; lets tests stub the ticket source.
#[async_trait::async_trait]
pub trait TicketSource: Send + Sync {
    async fn ticket(&self, req: TicketRequest) -> Result<String, ApiError>;
    /// `host:game_port` and certificate pin.
    fn game_addr(&self) -> (String, String);
}

#[async_trait::async_trait]
impl TicketSource for GateClient {
    async fn ticket(&self, req: TicketRequest) -> Result<String, ApiError> {
        GateClient::ticket(self, req).await
    }
    fn game_addr(&self) -> (String, String) {
        GateClient::game_addr(self)
    }
}

//! The channel as the gate sees it: signed pointers and manifests read from S3, verified,
//! cached for 30 seconds.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use async_trait::async_trait;
use dist_format::api::MANIFEST_LIMIT;
use dist_format::{
    ChannelPointer, LauncherRelease, Manifest, OwnerKey, Platform, S3Config, Signed, s3_keys,
    sha256_hex,
};
use rusty_s3::{Bucket, Credentials, S3Action, UrlStyle};

pub const CACHE_SECS: i64 = 30;
/// On a transport error the last good value is served for this long.
pub const STALE_SECS: i64 = 300;

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Unix-seconds clock; injected so tests control time.
pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

pub fn system_clock() -> Clock {
    Arc::new(|| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0)
    })
}

#[async_trait]
pub trait ObjectReader: Send + Sync {
    /// `None` when the object does not exist.
    async fn get(&self, key: &str) -> Result<Option<Vec<u8>>>;
    fn presign_get(&self, key: &str, ttl: Duration) -> String;
}

/// In-memory bucket for tests.
#[derive(Default)]
pub struct MemReader {
    objects: Mutex<HashMap<String, Vec<u8>>>,
    failing: std::sync::atomic::AtomicBool,
}

impl MemReader {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn put(&self, key: &str, bytes: Vec<u8>) {
        lock(&self.objects).insert(key.to_string(), bytes);
    }
    /// Make every `get` fail (simulated S3 outage).
    pub fn set_failing(&self, on: bool) {
        self.failing.store(on, std::sync::atomic::Ordering::SeqCst);
    }
    pub fn remove(&self, key: &str) {
        lock(&self.objects).remove(key);
    }
}

#[async_trait]
impl ObjectReader for MemReader {
    async fn get(&self, key: &str) -> Result<Option<Vec<u8>>> {
        if self.failing.load(std::sync::atomic::Ordering::SeqCst) {
            bail!("simulated storage outage");
        }
        Ok(lock(&self.objects).get(key).cloned())
    }
    fn presign_get(&self, key: &str, ttl: Duration) -> String {
        format!("mem://{key}?ttl={}", ttl.as_secs())
    }
}

pub struct S3Reader {
    bucket: Bucket,
    creds: Credentials,
    http: reqwest::Client,
}

/// Lifetime of the signature on the gate's own requests (the URL never leaves the process).
const SIGN_FOR: Duration = Duration::from_secs(60);

impl S3Reader {
    pub fn new(cfg: &S3Config) -> Result<Self> {
        let style = if cfg.path_style { UrlStyle::Path } else { UrlStyle::VirtualHost };
        let bucket = Bucket::new(
            cfg.endpoint.parse().context("bad S3 endpoint url")?,
            style,
            cfg.bucket.clone(),
            cfg.region.clone(),
        )
        .context("bad S3 bucket settings")?;
        let creds = Credentials::new(cfg.access_key.clone(), cfg.secret_key.clone());
        let http = reqwest::Client::builder().timeout(Duration::from_secs(30)).build()?;
        Ok(Self { bucket, creds, http })
    }
}

#[async_trait]
impl ObjectReader for S3Reader {
    async fn get(&self, key: &str) -> Result<Option<Vec<u8>>> {
        let url = self.bucket.get_object(Some(&self.creds), key).sign(SIGN_FOR);
        // `without_url`: the presigned URL carries the signature and must not reach logs.
        let resp = self.http.get(url).send().await.map_err(|e| e.without_url())?;
        let status = resp.status();
        if status.as_u16() == 404 {
            return Ok(None);
        }
        if !status.is_success() {
            bail!("S3 GET {key}: status {status}");
        }
        Ok(Some(resp.bytes().await.map_err(|e| e.without_url())?.to_vec()))
    }

    fn presign_get(&self, key: &str, ttl: Duration) -> String {
        self.bucket.get_object(Some(&self.creds), key).sign(ttl).to_string()
    }
}

/// A verified channel build for one platform. The gate keeps the parsed manifest for its own
/// checks (packs to presign); clients get only a link to the signed object.
#[derive(Debug, Clone)]
pub struct Current {
    pub build: String,
    pub manifest: Manifest,
    /// Bucket key of the signed manifest object.
    pub manifest_key: String,
    /// Byte length and hex sha256 of that object, exactly as read and verified.
    pub manifest_size: u64,
    pub manifest_sha256: String,
}

type CurrentCache = HashMap<Platform, (i64, Option<Current>)>;
type LatestEntry = Option<(Signed, LauncherRelease)>;

pub struct ChannelSource {
    reader: Arc<dyn ObjectReader>,
    channel: String,
    owner_keys: Vec<OwnerKey>,
    clock: Clock,
    current: Mutex<CurrentCache>,
    latest: Mutex<Option<(i64, LatestEntry)>>,
}

impl ChannelSource {
    pub fn new(
        reader: Arc<dyn ObjectReader>,
        channel: String,
        owner_keys: Vec<OwnerKey>,
        clock: Clock,
    ) -> Self {
        Self {
            reader,
            channel,
            owner_keys,
            clock,
            current: Mutex::new(HashMap::new()),
            latest: Mutex::new(None),
        }
    }

    pub fn reader(&self) -> &Arc<dyn ObjectReader> {
        &self.reader
    }

    /// The signed, validated build the channel points to for `platform`, or `None` if there is
    /// none or anything in the bucket fails verification. Cached for 30 s; transport errors
    /// are returned and not cached.
    pub async fn current(&self, platform: Platform) -> Result<Option<Current>> {
        // Unreleased platforms never get a build, whatever the bucket holds.
        if !Platform::RELEASED.contains(&platform) {
            return Ok(None);
        }
        let now = (self.clock)();
        let cached = lock(&self.current).get(&platform).cloned();
        if let Some((at, v)) = &cached
            && now - at < CACHE_SECS
        {
            return Ok(v.clone());
        }
        match self.fetch_current(platform).await {
            Ok(fresh) => {
                lock(&self.current).insert(platform, (now, fresh.clone()));
                Ok(fresh)
            }
            Err(e) => match cached {
                Some((at, v)) if now - at < STALE_SECS => {
                    eprintln!("gate: storage error, serving the cached channel: {e}");
                    Ok(v)
                }
                _ => Err(e),
            },
        }
    }

    async fn fetch_current(&self, platform: Platform) -> Result<Option<Current>> {
        let Some(ptr_bytes) = self.reader.get(&s3_keys::channel(&self.channel, platform)).await?
        else {
            return Ok(None);
        };
        let Some((pointer, _)) = self.verified::<ChannelPointer>(&ptr_bytes, "channel pointer")
        else {
            return Ok(None);
        };
        if pointer.format != 1 || pointer.channel != self.channel || pointer.platform != platform {
            eprintln!("gate: channel pointer for {} does not match the request, ignored", platform.as_str());
            return Ok(None);
        }
        let manifest_key = s3_keys::manifest(&pointer.build, platform);
        let Some(man_bytes) = self.reader.get(&manifest_key).await? else {
            eprintln!("gate: manifest of build {} ({}) is missing", pointer.build, platform.as_str());
            return Ok(None);
        };
        if man_bytes.len() as u64 > MANIFEST_LIMIT {
            eprintln!(
                "gate: manifest of build {} ({}) is {} bytes, over the launcher's limit of {MANIFEST_LIMIT}",
                pointer.build,
                platform.as_str(),
                man_bytes.len()
            );
            return Ok(None);
        }
        let Some((manifest, _)) = self.verified::<Manifest>(&man_bytes, "manifest") else {
            return Ok(None);
        };
        if let Err(e) = manifest.validate() {
            eprintln!("gate: manifest of build {} is invalid: {e}", pointer.build);
            return Ok(None);
        }
        if manifest.build != pointer.build || manifest.platform != platform {
            eprintln!("gate: manifest does not match its pointer (build {})", pointer.build);
            return Ok(None);
        }
        Ok(Some(Current {
            build: pointer.build,
            manifest,
            manifest_key,
            manifest_size: man_bytes.len() as u64,
            manifest_sha256: sha256_hex(&man_bytes),
        }))
    }

    /// Parse and verify a signed document; failures are logged (no secrets) and give `None`.
    fn verified<T: serde::de::DeserializeOwned>(&self, bytes: &[u8], what: &str) -> Option<(T, Signed)> {
        let signed: Signed = match serde_json::from_slice(bytes) {
            Ok(s) => s,
            Err(_) => {
                eprintln!("gate: {what} in the bucket is not a signed document");
                return None;
            }
        };
        match signed.verify::<T>(&self.owner_keys) {
            Ok(v) => Some((v, signed)),
            Err(e) => {
                eprintln!("gate: {what} failed verification: {e}");
                None
            }
        }
    }

    /// Signed `launcher/latest.json`, or `None` if absent or invalid. Cached for 30 s.
    pub async fn latest(&self) -> Result<Option<(Signed, LauncherRelease)>> {
        let now = (self.clock)();
        if let Some((at, v)) = &*lock(&self.latest)
            && now - at < CACHE_SECS
        {
            return Ok(v.clone());
        }
        let fresh = match self.reader.get(s3_keys::LATEST).await? {
            None => None,
            Some(bytes) => self
                .verified::<LauncherRelease>(&bytes, "launcher release")
                .and_then(|(rel, signed)| {
                    if rel.format == 1 {
                        Some((signed, rel))
                    } else {
                        eprintln!("gate: launcher release has unsupported format {}", rel.format);
                        None
                    }
                }),
        };
        *lock(&self.latest) = Some((now, fresh.clone()));
        Ok(fresh)
    }
}

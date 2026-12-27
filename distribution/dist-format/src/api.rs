//! JSON bodies of the gate's HTTP API (`/v1/session`, `/v1/ticket`), shared with the launcher.

use crate::Signed;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// `POST /v1/session`. `platform` stays a string: the gate answers an unknown one with 400
/// `bad_request` instead of a framework-level deserialization error.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionRequest {
    pub key: String,
    pub launcher_version: String,
    pub platform: String,
    pub installed_build: Option<String>,
}

/// Largest signed manifest object the launcher downloads (and the gate announces).
pub const MANIFEST_LIMIT: u64 = 64 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionResponse {
    pub nick: String,
    pub build: String,
    /// Where the signed manifest of `build` lies. Not the manifest itself: a big build's
    /// manifest is megabytes, the session answer stays a few KB.
    pub manifest: ManifestLink,
    /// Pack id -> presigned download URL.
    pub packs: BTreeMap<String, String>,
    pub launcher: Option<LauncherInfo>,
    /// For the game's bug reports; none from a gate older than the tokens.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub report_token: Option<crate::report_token::ReportToken>,
}

/// The signed manifest object `s3_keys::manifest(build, platform)`: a `Signed` whose payload
/// is the `Manifest`. Only the owner signature inside vouches for the content; `size` and
/// `sha256` (of the object bytes, as the gate read and verified them) only catch a wrong or
/// truncated download early.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestLink {
    /// Presigned download URL. Never shown, logged or put into errors.
    pub url: String,
    pub size: u64,
    pub sha256: String,
}

/// Leaves out the URL: it carries a signature that must not reach logs.
impl std::fmt::Debug for ManifestLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ManifestLink")
            .field("url", &"<redacted>")
            .field("size", &self.size)
            .field("sha256", &self.sha256)
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LauncherInfo {
    /// Signed `LauncherRelease`.
    pub release: Signed,
    /// Presigned URL of the launcher file for the requested platform.
    pub url: String,
}

/// `POST /v1/ticket`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TicketRequest {
    pub key: String,
    pub platform: String,
    pub installed_build: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TicketResponse {
    pub ticket: String,
}

/// Machine-readable error codes of the API; the HTTP status is fixed per code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApiErrorCode {
    UnknownKey,
    Revoked,
    RateLimited,
    OutdatedBuild,
    NoBuild,
    BadRequest,
}

impl ApiErrorCode {
    pub fn http_status(self) -> u16 {
        match self {
            ApiErrorCode::UnknownKey => 401,
            ApiErrorCode::Revoked => 403,
            ApiErrorCode::RateLimited => 429,
            ApiErrorCode::OutdatedBuild => 409,
            ApiErrorCode::NoBuild => 503,
            ApiErrorCode::BadRequest => 400,
        }
    }
}

/// Error body: `{ "error": "<code>" }`, plus `retry_after` (seconds) for `rate_limited`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiError {
    pub error: ApiErrorCode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_after: Option<u64>,
}

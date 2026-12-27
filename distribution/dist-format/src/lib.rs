//! Shared formats for the Kubache alpha distribution: signatures, manifests, keys.

pub mod api;
mod docs;
mod manifest;
mod packing;
mod platform;
pub mod report_token;
mod s3_config;
pub mod s3_keys;
mod signed;
pub mod tester_key;

pub use docs::{ChannelPointer, GateAddr, Gates, LauncherRelease, ReleaseFile};
pub use manifest::{FileEntry, Manifest, PackEntry, is_hex64, path_is_safe};
pub use packing::{LARGE_FILE, PACK_LIMIT, SourceFile, plan_packs, read_pack, write_pack};
pub use platform::Platform;
pub use s3_config::S3Config;
pub use signed::{OwnerKey, Signed, sign};

use sha2::{Digest, Sha256};
use std::io::{self, Read};
use std::path::Path;

#[derive(Debug, thiserror::Error)]
pub enum FormatError {
    #[error("bad base64: {0}")]
    Base64(String),
    #[error("bad json: {0}")]
    Json(String),
    #[error("unknown signing key id: {0}")]
    UnknownKeyId(String),
    #[error("signature check failed")]
    BadSignature,
    #[error("bad public key")]
    BadKey,
    #[error("unsafe path: {0:?}")]
    UnsafePath(String),
    #[error("duplicate path (case-insensitive): {0:?}")]
    DuplicatePath(String),
    #[error("duplicate pack id: {0:?}")]
    DuplicatePack(String),
    #[error("bad sha256 (need 64 lowercase hex chars): {0:?}")]
    BadHash(String),
    #[error("file {path:?} refers to missing pack {pack:?}")]
    DanglingPack { path: String, pack: String },
    #[error("launch file {0:?} is not in files")]
    DanglingLaunch(String),
    #[error("unsupported format version {0}")]
    UnsupportedFormat(u32),
    #[error("bad tester key: {0}")]
    BadTesterKey(&'static str),
    #[error("bad pack archive: {0}")]
    BadPack(String),
    #[error("pack entry {0:?} is not a regular file")]
    NonRegularEntry(String),
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    data_encoding::HEXLOWER.encode(&Sha256::digest(bytes))
}

/// Hex sha256 and byte length of a file, streamed.
pub fn sha256_file(path: &Path) -> io::Result<(String, u64)> {
    let mut f = std::fs::File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
        total += n as u64;
    }
    Ok((data_encoding::HEXLOWER.encode(&h.finalize()), total))
}

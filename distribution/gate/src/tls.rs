//! The gate's persistent secrets in `data_dir`: the TLS identity (`tls.crt`, `tls.key`, PEM)
//! the ticket HMAC secret (`ticket.secret`) and the bug report token key (`report.key`, an
//! ed25519 seed), 32 raw bytes each.
//!
//! The launcher pins the certificate fingerprint, so an identity is never regenerated over
//! existing files: a half-present or unreadable pair is an error, not a reason to start over.
//! Files are written to a temp name and renamed, so a crash cannot leave a half-written file.
//! On unix the data dir is 0700 and every file 0600.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use dist_format::sha256_hex;
use rand::RngCore;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use tokio_rustls::TlsAcceptor;

pub const CERT_FILE: &str = "tls.crt";
pub const KEY_FILE: &str = "tls.key";
pub const SECRET_FILE: &str = "ticket.secret";
pub const REPORT_KEY_FILE: &str = "report.key";
const CERT_CN: &str = "kubache-gate";

pub struct Identity {
    pub cert_der: Vec<u8>,
    pub key_der: Vec<u8>,
    /// Lowercase hex sha256 of `cert_der`: what `gates.json` and `baked.toml` pin.
    pub cert_sha256: String,
}

impl std::fmt::Debug for Identity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Identity")
            .field("cert_sha256", &self.cert_sha256)
            .field("key_der", &"<redacted>")
            .finish()
    }
}

/// Creates `dir` (0700 on unix) if it does not exist.
pub fn ensure_data_dir(dir: &Path) -> Result<()> {
    let existed = dir.exists();
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    #[cfg(unix)]
    if !existed {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
            .with_context(|| format!("chmod {}", dir.display()))?;
    }
    #[cfg(not(unix))]
    let _ = existed;
    Ok(())
}

/// Sets 0600 on unix; nothing on other platforms.
pub fn restrict_file(path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
            .with_context(|| format!("chmod {}", path.display()))?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

/// Creates an empty file (0600 on unix) if it is missing, so a database opened on it never
/// exists with looser rights.
pub fn precreate_private(path: &Path) -> Result<()> {
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(path).with_context(|| format!("creating {}", path.display()))?;
    Ok(())
}

fn tmp_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().expect("file name").to_os_string();
    name.push(".tmp");
    path.with_file_name(name)
}

/// Writes the temp file (created 0600 on unix) fully and syncs it; `commit` renames it.
fn write_tmp(path: &Path, bytes: &[u8]) -> Result<PathBuf> {
    let tmp = tmp_path(path);
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts.open(&tmp).with_context(|| format!("writing {}", tmp.display()))?;
    f.write_all(bytes).with_context(|| format!("writing {}", tmp.display()))?;
    f.sync_all().with_context(|| format!("syncing {}", tmp.display()))?;
    Ok(tmp)
}

fn commit(tmp: &Path, path: &Path) -> Result<()> {
    std::fs::rename(tmp, path)
        .with_context(|| format!("renaming {} to {}", tmp.display(), path.display()))
}

/// Loads `tls.crt` / `tls.key` from `data_dir`, generating a 100-year self-signed pair
/// (CN `kubache-gate`) when neither exists. Exactly one of them existing is an error.
pub fn load_or_create_identity(data_dir: &Path) -> Result<Identity> {
    ensure_data_dir(data_dir)?;
    let (crt, key) = (data_dir.join(CERT_FILE), data_dir.join(KEY_FILE));
    match (crt.exists(), key.exists()) {
        (true, true) => {}
        (false, false) => generate(&crt, &key)?,
        _ => bail!(
            "{CERT_FILE} and {KEY_FILE} must both exist or both be absent in {}; refusing to \
             regenerate, launchers pin this certificate",
            data_dir.display()
        ),
    }
    let crt_pem = std::fs::read(&crt).with_context(|| format!("reading {}", crt.display()))?;
    let key_pem = std::fs::read(&key).with_context(|| format!("reading {}", key.display()))?;
    let cert = CertificateDer::from_pem_slice(&crt_pem)
        .with_context(|| format!("{} is not a PEM certificate", crt.display()))?;
    let key = PrivateKeyDer::from_pem_slice(&key_pem)
        .with_context(|| format!("{} is not a PEM private key", key.display()))?;
    Ok(Identity {
        cert_sha256: sha256_hex(cert.as_ref()),
        cert_der: cert.as_ref().to_vec(),
        key_der: key.secret_der().to_vec(),
    })
}

fn generate(crt: &Path, key: &Path) -> Result<()> {
    let mut params = rcgen::CertificateParams::new(vec![CERT_CN.to_string()])?;
    params.distinguished_name.push(rcgen::DnType::CommonName, CERT_CN);
    params.not_before = rcgen::date_time_ymd(2025, 1, 1);
    params.not_after = rcgen::date_time_ymd(2125, 1, 1);
    let pair = rcgen::KeyPair::generate()?;
    let cert = params.self_signed(&pair)?;
    // Key first: a crash between the renames leaves only the key, which load refuses loudly.
    let key_tmp = write_tmp(key, pair.serialize_pem().as_bytes())?;
    let crt_tmp = write_tmp(crt, cert.pem().as_bytes())?;
    commit(&key_tmp, key)?;
    commit(&crt_tmp, crt)
}

/// Loads `ticket.secret` (exactly 32 bytes) or creates it with OS randomness.
pub fn load_or_create_ticket_secret(data_dir: &Path) -> Result<[u8; 32]> {
    load_or_create_32(data_dir, SECRET_FILE)
}

/// Loads `report.key` (exactly 32 bytes) or creates it with OS randomness. The report receiver
/// holds its public half, so it is never replaced either.
pub fn load_or_create_report_key(data_dir: &Path) -> Result<[u8; 32]> {
    load_or_create_32(data_dir, REPORT_KEY_FILE)
}

fn load_or_create_32(data_dir: &Path, file: &str) -> Result<[u8; 32]> {
    ensure_data_dir(data_dir)?;
    let path = data_dir.join(file);
    if path.exists() {
        let bytes = std::fs::read(&path).with_context(|| format!("reading {}", path.display()))?;
        return <[u8; 32]>::try_from(bytes.as_slice()).map_err(|_| {
            anyhow::anyhow!(
                "{} must be exactly 32 bytes, found {}; not replacing it",
                path.display(),
                bytes.len()
            )
        });
    }
    let mut secret = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut secret);
    let tmp = write_tmp(&path, &secret)?;
    commit(&tmp, &path)?;
    Ok(secret)
}

/// rustls server config for the game entry: TLS 1.2 and 1.3, no client auth.
#[allow(deprecated)] // the replacement adds post-quantum groups this gate does not need
pub fn acceptor(identity: &Identity) -> Result<TlsAcceptor> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let key = PrivateKeyDer::try_from(identity.key_der.clone())
        .map_err(|e| anyhow::anyhow!("bad TLS key: {e}"))?;
    let cfg = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(vec![CertificateDer::from(identity.cert_der.clone())], key)?;
    Ok(TlsAcceptor::from(Arc::new(cfg)))
}

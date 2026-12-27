//! One-time entry tickets: `base64url(json) "." base64url(hmac_sha256(json_b64))`, no padding.
//!
//! Size: with nick <= 16 and build <= 64 characters an encoded ticket is under 450 bytes.
//! `verify` rejects anything longer than [`MAX_TICKET_LEN`] (1024), so the ticket always fits
//! the u16 length of the `KBG1` preamble (65535) with a wide margin. Callers of `issue` must
//! keep `nick` and `build` short (the gate validates nicks; builds are short ids).

use std::collections::HashMap;
use std::sync::Mutex;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use dist_format::Platform;
use hmac::{Hmac, Mac};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::Sha256;

pub const TICKET_TTL_SECS: i64 = 120;
/// Longest ticket string `verify` accepts.
pub const MAX_TICKET_LEN: usize = 1024;

type HmacSha256 = Hmac<Sha256>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TicketClaims {
    pub nick: String,
    pub build: String,
    pub platform: Platform,
    pub exp: i64,
    /// 16 random bytes, hex.
    pub nonce: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum TicketError {
    #[error("malformed or forged ticket")]
    Bad,
    #[error("ticket expired")]
    Expired,
}

pub struct TicketSigner {
    secret: [u8; 32],
}

impl TicketSigner {
    pub fn new(secret: [u8; 32]) -> Self {
        Self { secret }
    }

    fn mac(&self) -> HmacSha256 {
        HmacSha256::new_from_slice(&self.secret).expect("hmac accepts any key length")
    }

    /// `now` is unix seconds; the ticket is valid through `now + TICKET_TTL_SECS`.
    pub fn issue(&self, nick: &str, build: &str, platform: Platform, now: i64) -> String {
        let mut nonce = [0u8; 16];
        rand::thread_rng().fill_bytes(&mut nonce);
        let claims = TicketClaims {
            nick: nick.to_string(),
            build: build.to_string(),
            platform,
            exp: now + TICKET_TTL_SECS,
            nonce: nonce.iter().map(|b| format!("{b:02x}")).collect(),
        };
        let json = serde_json::to_vec(&claims).expect("claims serialize");
        let body = URL_SAFE_NO_PAD.encode(json);
        let mut mac = self.mac();
        mac.update(body.as_bytes());
        let tag = URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes());
        format!("{body}.{tag}")
    }

    pub fn verify(&self, ticket: &str, now: i64) -> Result<TicketClaims, TicketError> {
        if ticket.len() > MAX_TICKET_LEN {
            return Err(TicketError::Bad);
        }
        let (body, tag) = ticket.split_once('.').ok_or(TicketError::Bad)?;
        let tag = URL_SAFE_NO_PAD.decode(tag).map_err(|_| TicketError::Bad)?;
        let mut mac = self.mac();
        mac.update(body.as_bytes());
        // constant-time comparison
        mac.verify_slice(&tag).map_err(|_| TicketError::Bad)?;
        let json = URL_SAFE_NO_PAD.decode(body).map_err(|_| TicketError::Bad)?;
        let claims: TicketClaims = serde_json::from_slice(&json).map_err(|_| TicketError::Bad)?;
        if now > claims.exp {
            return Err(TicketError::Expired);
        }
        Ok(claims)
    }
}

/// Remembers used nonces until their ticket expires. Shareable across tasks.
#[derive(Default)]
pub struct ReplayGuard {
    used: Mutex<HashMap<String, i64>>,
}

impl ReplayGuard {
    pub fn new() -> Self {
        Self::default()
    }

    /// `true` the first time a nonce is seen, `false` on a repeat. Entries whose `exp` has
    /// passed (`exp < now`) are dropped, so the set stays bounded by tickets issued per TTL.
    pub fn check_and_store(&self, nonce: &str, exp: i64, now: i64) -> bool {
        let mut used = self.used.lock().unwrap_or_else(|e| e.into_inner());
        used.retain(|_, e| *e >= now);
        if used.contains_key(nonce) {
            return false;
        }
        used.insert(nonce.to_string(), exp);
        true
    }

    /// Number of remembered nonces.
    pub fn len(&self) -> usize {
        self.used.lock().unwrap_or_else(|e| e.into_inner()).len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

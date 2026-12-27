//! Bug report tokens (REPORT-01): the gate gives one to a tester whose key it checked, the
//! launcher hands it to the game, the game sends it with a report, and the receiver checks it
//! with the gate's public key. `base64url(json) "." base64url(ed25519)`, no padding.

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize};

use crate::FormatError;

/// How long a token is good: a long evening's play and the next day.
pub const TOKEN_TTL_SECS: i64 = 72 * 3600;
/// The longest token anyone passes on or reads.
pub const MAX_TOKEN_LEN: usize = 1024;
/// The launcher gives the game its token in this variable (not in argv, which others can see).
pub const TOKEN_ENV: &str = "KUBACHE_REPORT_TOKEN";
/// Signed in front of the claims, so this key's signatures mean nothing anywhere else.
const DOMAIN: &[u8] = b"kubache-report-token-v1\n";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenClaims {
    /// The nick the tester's key is bound to.
    pub nick: String,
    /// The channel's build when the token was given.
    pub build: String,
    /// Unix seconds; good through this second.
    pub exp: i64,
}

/// A token as it travels. `Debug` leaves it out: it must not reach logs.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ReportToken(pub String);

impl std::fmt::Debug for ReportToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ReportToken(<redacted>)")
    }
}

impl ReportToken {
    /// Whether it can go into an environment variable and an HTTP header as it is.
    pub fn is_plain(&self) -> bool {
        !self.0.is_empty()
            && self.0.len() <= MAX_TOKEN_LEN
            && self.0.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum TokenError {
    #[error("malformed or forged token")]
    Bad,
    #[error("token expired")]
    Expired,
}

fn message(body: &str) -> Vec<u8> {
    [DOMAIN, body.as_bytes()].concat()
}

pub struct TokenSigner {
    key: SigningKey,
}

impl TokenSigner {
    pub fn new(secret: [u8; 32]) -> Self {
        Self { key: SigningKey::from_bytes(&secret) }
    }

    /// Base64 of the public key, for the receiver's `--gate-key`.
    pub fn public_base64(&self) -> String {
        STANDARD.encode(self.key.verifying_key().as_bytes())
    }

    pub fn issue(&self, nick: &str, build: &str, now: i64) -> ReportToken {
        let claims = TokenClaims {
            nick: nick.to_owned(),
            build: build.to_owned(),
            exp: now + TOKEN_TTL_SECS,
        };
        let body = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&claims).expect("claims serialize"));
        let sig = self.key.sign(&message(&body));
        ReportToken(format!("{body}.{}", URL_SAFE_NO_PAD.encode(sig.to_bytes())))
    }
}

/// A gate's public key, as `kubache-gate report-key` prints it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GateKey(VerifyingKey);

impl std::str::FromStr for GateKey {
    type Err = FormatError;

    fn from_str(b64: &str) -> Result<Self, FormatError> {
        let bytes = STANDARD.decode(b64.trim()).map_err(|e| FormatError::Base64(e.to_string()))?;
        let bytes: [u8; 32] = bytes.try_into().map_err(|_| FormatError::BadKey)?;
        VerifyingKey::from_bytes(&bytes).map(GateKey).map_err(|_| FormatError::BadKey)
    }
}

/// The claims of a token one of `keys` signed and that is still good at `now`.
pub fn verify(token: &str, keys: &[GateKey], now: i64) -> Result<TokenClaims, TokenError> {
    if token.len() > MAX_TOKEN_LEN {
        return Err(TokenError::Bad);
    }
    let (body, sig) = token.split_once('.').ok_or(TokenError::Bad)?;
    let sig = URL_SAFE_NO_PAD.decode(sig).map_err(|_| TokenError::Bad)?;
    let sig = Signature::from_slice(&sig).map_err(|_| TokenError::Bad)?;
    let message = message(body);
    if !keys.iter().any(|k| k.0.verify_strict(&message, &sig).is_ok()) {
        return Err(TokenError::Bad);
    }
    let json = URL_SAFE_NO_PAD.decode(body).map_err(|_| TokenError::Bad)?;
    let claims: TokenClaims = serde_json::from_slice(&json).map_err(|_| TokenError::Bad)?;
    if now > claims.exp {
        return Err(TokenError::Expired);
    }
    Ok(claims)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_797_912_000;

    #[test]
    fn a_token_is_good_until_it_expires_and_only_under_its_key() {
        let gate = TokenSigner::new([7; 32]);
        let key: GateKey = gate.public_base64().parse().unwrap();
        let other: GateKey = TokenSigner::new([8; 32]).public_base64().parse().unwrap();
        let t = gate.issue("Steve_1", "alpha-12", NOW);
        assert!(t.is_plain());
        assert_eq!(format!("{t:?}"), "ReportToken(<redacted>)");

        let both = [other.clone(), key.clone()];
        let claims = verify(&t.0, &both, NOW + TOKEN_TTL_SECS).unwrap();
        assert_eq!((claims.nick.as_str(), claims.build.as_str()), ("Steve_1", "alpha-12"));
        assert_eq!(verify(&t.0, &both, NOW + TOKEN_TTL_SECS + 1), Err(TokenError::Expired));
        assert_eq!(verify(&t.0, &[other], NOW), Err(TokenError::Bad));
        assert_eq!(verify(&t.0, &[], NOW), Err(TokenError::Bad));
    }

    #[test]
    fn altered_tokens_are_bad() {
        let gate = TokenSigner::new([7; 32]);
        let keys = [gate.public_base64().parse().unwrap()];
        let t = gate.issue("Steve_1", "alpha-12", NOW).0;
        let (body, sig) = t.split_once('.').unwrap();
        let forged = URL_SAFE_NO_PAD.encode(
            serde_json::to_vec(&TokenClaims {
                nick: "Owner".into(),
                build: "alpha-12".into(),
                exp: i64::MAX,
            })
            .unwrap(),
        );
        // The claims signed without the domain: another use of the same key.
        let bare = URL_SAFE_NO_PAD.encode(gate.key.sign(body.as_bytes()).to_bytes());
        for bad in [
            String::new(),
            ".".into(),
            body.into(),
            format!("{body}."),
            format!("{forged}.{sig}"),
            format!("{body}.{bare}"),
            format!("{t}.x"),
            "x".repeat(MAX_TOKEN_LEN + 1),
        ] {
            assert_eq!(verify(&bad, &keys, NOW), Err(TokenError::Bad), "{bad}");
        }
        assert!(!ReportToken("a\0b".into()).is_plain());
        assert!(!ReportToken("a\r\nX: y".into()).is_plain());
        assert!("not a key".parse::<GateKey>().is_err());
    }
}

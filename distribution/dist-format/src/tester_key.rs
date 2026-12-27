use crate::FormatError;
use data_encoding::BASE32_NOPAD;
use rand::RngCore;
use sha2::{Digest, Sha256};

const PREFIX: &str = "kb1-";
const BODY_LEN: usize = 26; // base32 of 16 bytes, no padding

pub fn generate() -> String {
    let mut bytes = [0u8; 16];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    format!("{PREFIX}{}", BASE32_NOPAD.encode(&bytes))
}

/// Canonical form: `kb1-` + 26 upper-case base32 characters.
pub fn normalize(input: &str) -> Result<String, FormatError> {
    let s: String = input.chars().filter(|c| !c.is_whitespace()).collect();
    let lower = s.to_ascii_lowercase();
    let body = lower
        .strip_prefix(PREFIX)
        .ok_or(FormatError::BadTesterKey("missing kb1- prefix"))?;
    let body: String = body
        .chars()
        .filter(|c| *c != '-')
        .collect::<String>()
        .to_ascii_uppercase();
    if body.len() != BODY_LEN {
        return Err(FormatError::BadTesterKey("wrong length"));
    }
    if !body
        .bytes()
        .all(|b| b.is_ascii_uppercase() || (b'2'..=b'7').contains(&b))
    {
        return Err(FormatError::BadTesterKey("invalid characters"));
    }
    Ok(format!("{PREFIX}{body}"))
}

pub fn hash(normalized: &str) -> [u8; 32] {
    Sha256::digest(normalized.as_bytes()).into()
}

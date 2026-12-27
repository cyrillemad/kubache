use crate::FormatError;
use base64::{Engine, engine::general_purpose::STANDARD};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

/// A signed JSON document. `payload` is the base64 of the raw JSON bytes that were signed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Signed {
    pub payload: String,
    pub signature: String,
    pub key_id: String,
}

#[derive(Debug, Clone)]
pub struct OwnerKey {
    pub id: String,
    pub key: VerifyingKey,
}

impl OwnerKey {
    pub fn from_base64(id: &str, b64: &str) -> Result<OwnerKey, FormatError> {
        let bytes = STANDARD
            .decode(b64.trim())
            .map_err(|e| FormatError::Base64(e.to_string()))?;
        let arr: [u8; 32] = bytes.try_into().map_err(|_| FormatError::BadKey)?;
        let key = VerifyingKey::from_bytes(&arr).map_err(|_| FormatError::BadKey)?;
        Ok(OwnerKey { id: id.to_string(), key })
    }
}

pub fn sign<T: Serialize>(value: &T, key: &SigningKey, key_id: &str) -> Signed {
    let bytes = serde_json::to_vec(value).expect("value serializes to json");
    let sig = key.sign(&bytes);
    Signed {
        payload: STANDARD.encode(&bytes),
        signature: STANDARD.encode(sig.to_bytes()),
        key_id: key_id.to_string(),
    }
}

impl Signed {
    pub fn verify<T: DeserializeOwned>(&self, keys: &[OwnerKey]) -> Result<T, FormatError> {
        let owner = keys
            .iter()
            .find(|k| k.id == self.key_id)
            .ok_or_else(|| FormatError::UnknownKeyId(self.key_id.clone()))?;
        let bytes = STANDARD
            .decode(&self.payload)
            .map_err(|e| FormatError::Base64(e.to_string()))?;
        let sig_bytes = STANDARD
            .decode(&self.signature)
            .map_err(|e| FormatError::Base64(e.to_string()))?;
        let sig = Signature::from_slice(&sig_bytes).map_err(|_| FormatError::BadSignature)?;
        owner
            .key
            .verify_strict(&bytes, &sig)
            .map_err(|_| FormatError::BadSignature)?;
        serde_json::from_slice(&bytes).map_err(|e| FormatError::Json(e.to_string()))
    }
}

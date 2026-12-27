use crate::store::ObjectStore;
use anyhow::{Context, Result, bail};
use dist_format::{GateAddr, Gates, s3_keys, sign};
use ed25519_dalek::SigningKey;

/// Writes the signed, publicly readable list of gate addresses.
pub fn publish_gates(
    store: &dyn ObjectStore,
    signer: &SigningKey,
    key_id: &str,
    gates: &[GateAddr],
) -> Result<()> {
    if gates.is_empty() {
        bail!("at least one gate is required");
    }
    let doc = Gates { format: 1, gates: gates.to_vec() };
    let json = serde_json::to_vec(&sign(&doc, signer, key_id))?;
    store.put(s3_keys::GATES, &json, true).context("uploading public/gates.json")
}

//! The API vocabulary re-exported by `sunrise-mod-api`.
#![deny(missing_docs)]
#![forbid(unsafe_code)]
#![deny(ambiguous_glob_reexports)]
extern crate self as mod_api;

use std::sync::{Arc, OnceLock};

use serde_json::{Map, Value};
use std::time::Duration;

/// Project a point on a moving support into its displayed world position.
/// Inputs are the interpolated carrier origin, local contact, fractional tick
/// and render animation time (in ticks, including the sub-tick phase).
/// Returning None keeps the ordinary entity renderer. Client-only, never serialized.
pub type CarrierProjection =
    Arc<dyn Fn([f64; 3], [f64; 3], f32, f64) -> Option<[f64; 3]> + Send + Sync>;

mod generated_host {
    include!(concat!(env!("OUT_DIR"), "/mod_api_generated_host.rs"));
}

// no wire: type alias inherits the Wire policy of its tuple or Result target.
/// Result of accessing or decoding an attachment.
pub type AttachmentResult<T> = std::result::Result<T, AttachmentError>;

mod generated {
    include!(concat!(env!("OUT_DIR"), "/mod_api_generated.rs"));
}

include!(concat!(env!("OUT_DIR"), "/mod_api_exports_root.rs"));

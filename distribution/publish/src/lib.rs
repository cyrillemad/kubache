//! Owner-side publishing: cut builds into packs, upload them, sign manifests.

pub mod build;
pub mod config;
pub mod flip;
pub mod gates;
pub mod keygen;
pub mod release;
pub mod store;

pub use build::{BuildReport, list_builds, publish_build};
pub use config::PublishConfig;
pub use flip::{ChannelHistory, ChannelState, DEFAULT_KEEP, channel_state, PruneReport, flip, flip_and_prune, history_key, prune, read_history};
pub use gates::publish_gates;
pub use keygen::keygen;
pub use release::{launcher_version, publish_launcher};
pub use store::{DirStore, ObjectStore, S3Store};

/// Build ids, channel names and versions become S3 key segments: `[A-Za-z0-9._-]+` only.
pub fn check_id(what: &str, s: &str) -> anyhow::Result<()> {
    let ok = !s.is_empty()
        && s != "."
        && s != ".."
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
    if !ok {
        anyhow::bail!("bad {what} {s:?}: only A-Z a-z 0-9 . _ - are allowed");
    }
    Ok(())
}

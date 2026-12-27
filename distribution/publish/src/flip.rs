use crate::check_id;
use crate::store::ObjectStore;
use anyhow::{Context, Result, bail};
use base64::{Engine, engine::general_purpose::STANDARD};
use dist_format::{ChannelPointer, Manifest, OwnerKey, Platform, Signed, s3_keys, sign};
use ed25519_dalek::SigningKey;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// Builds kept in the store when `keep` is not given: the live one and the two before it.
pub const DEFAULT_KEEP: usize = 3;
/// The channel's history holds at most this many build ids.
const HISTORY_MAX: usize = 50;

/// `history/<channel>.json`: the builds the channel pointed at, the live one first. Not under
/// `channels/`: everything there is a signed pointer (`build` reads them all).
/// Only the publisher reads it, to decide which builds stay in the store; the gate and the
/// launchers trust the signed pointers, never this file, so it is not signed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelHistory {
    pub format: u32,
    pub builds: Vec<String>,
}

pub fn history_key(channel: &str) -> String {
    format!("history/{channel}.json")
}

/// The channel's history; none yet (or unreadable) is empty: then only the live build is known.
pub fn read_history(store: &dyn ObjectStore, channel: &str) -> Result<ChannelHistory> {
    let key = history_key(channel);
    Ok(match store.get(&key).with_context(|| format!("reading {key}"))? {
        Some(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|e| {
            eprintln!("warning: {key} is unreadable ({e}); treating the history as empty");
            ChannelHistory::default()
        }),
        None => ChannelHistory::default(),
    })
}

/// `history` with `build` moved to the front (a rollback brings an older build back to the top).
fn with_front(history: &ChannelHistory, build: &str) -> ChannelHistory {
    let mut builds = vec![build.to_string()];
    builds.extend(history.builds.iter().filter(|b| *b != build).cloned());
    builds.truncate(HISTORY_MAX);
    ChannelHistory { format: 1, builds }
}

/// The builds to keep: `live` and the ones the channel pointed at before it, `keep` in all.
fn kept_builds(history: &ChannelHistory, live: &str, keep: usize) -> Vec<String> {
    let mut out = with_front(history, live).builds;
    out.truncate(keep.max(1));
    out
}

/// Loads `builds/<build>/<platform>.json`; it must exist, carry a valid owner signature,
/// pass `validate()`, name this build and platform, and list at least one pack.
fn load_manifest(
    store: &dyn ObjectStore,
    owners: &[OwnerKey],
    build: &str,
    p: Platform,
) -> Result<Manifest> {
    let key = s3_keys::manifest(build, p);
    let bytes = store
        .get(&key)
        .with_context(|| format!("reading {key}"))?
        .with_context(|| format!("build {build} has no manifest for {} ({key})", p.as_str()))?;
    let signed: Signed = serde_json::from_slice(&bytes).with_context(|| format!("parsing {key}"))?;
    let m: Manifest = signed.verify(owners).with_context(|| format!("verifying {key}"))?;
    m.validate().with_context(|| format!("{key} is invalid"))?;
    if m.build != build || m.platform != p {
        bail!(
            "{key} describes build {} / {}, not {build} / {}",
            m.build,
            m.platform.as_str(),
            p.as_str()
        );
    }
    if m.packs.is_empty() {
        bail!("{key} lists no packs");
    }
    Ok(m)
}

fn load_all(store: &dyn ObjectStore, owners: &[OwnerKey], build: &str) -> Result<Vec<Manifest>> {
    Platform::RELEASED.iter().map(|&p| load_manifest(store, owners, build, p)).collect()
}

/// Points `channel` at `build` for every released platform. Every manifest must pass
/// the checks of `load_manifest`; otherwise nothing is written.
pub fn flip(
    store: &dyn ObjectStore,
    signer: &SigningKey,
    key_id: &str,
    channel: &str,
    build: &str,
) -> Result<()> {
    flip_and_prune(store, signer, key_id, channel, build, None, false).map(|_| ())
}

/// Flip plus prune in one verified pass. `prune_keep`: `Some(k)` prunes down to the live build
/// and the `k - 1` builds the channel pointed at before it; `None` does not prune. With `dry_run`
/// the same checks run but nothing is written or deleted; the report shows what a real run
/// would delete. A flip back to a build that is still in the store is a rollback: no rebuild.
pub fn flip_and_prune(
    store: &dyn ObjectStore,
    signer: &SigningKey,
    key_id: &str,
    channel: &str,
    build: &str,
    prune_keep: Option<usize>,
    dry_run: bool,
) -> Result<PruneReport> {
    check_id("channel", channel)?;
    check_id("build", build)?;
    let owners = [OwnerKey { id: key_id.to_string(), key: signer.verifying_key() }];
    let manifests = load_all(store, &owners, build)?;
    let mut history = read_history(store, channel)?;
    if history.builds.is_empty() {
        // A channel from before the history: remember the build it points at now, so the
        // first flip with history keeps it to roll back to.
        if let Some(prev) = pointed_build(store, &owners, channel) {
            history.builds.push(prev);
        }
    }
    if !dry_run {
        // Every pack the build needs must be there before testers are pointed at it (an
        // interrupted or concurrent run may have pruned or never uploaded one).
        let mut checked = HashSet::new();
        for m in &manifests {
            for pk in &m.packs {
                let key = s3_keys::pack(&pk.id);
                if checked.insert(key.clone()) && !store.exists(&key).with_context(|| format!("checking {key}"))? {
                    bail!("build {build} needs {key}, which is missing from the store; publish the build again (build --force)");
                }
            }
        }
        for &p in Platform::RELEASED {
            let ptr = ChannelPointer {
                format: 1,
                channel: channel.to_string(),
                platform: p,
                build: build.to_string(),
            };
            let key = s3_keys::channel(channel, p);
            let json = serde_json::to_vec(&sign(&ptr, signer, key_id))?;
            store.put(&key, &json, false).with_context(|| format!("uploading {key}"))?;
        }
    }
    if !dry_run {
        let key = history_key(channel);
        let json = serde_json::to_vec_pretty(&with_front(&history, build))?;
        store.put(&key, &json, false).with_context(|| format!("uploading {key}"))?;
    }
    let Some(keep) = prune_keep else {
        return Ok(PruneReport::default());
    };
    check_keep(keep)?;
    prune_checked(store, &manifests, &kept_builds(&history, build, keep), dry_run)
}

/// The build the channel's first released platform points at, if its pointer is there and
/// carries a valid owner signature.
fn pointed_build(store: &dyn ObjectStore, owners: &[OwnerKey], channel: &str) -> Option<String> {
    pointed_build_for(store, owners, channel, *Platform::RELEASED.first()?)
}

fn pointed_build_for(store: &dyn ObjectStore, owners: &[OwnerKey], channel: &str, p: Platform) -> Option<String> {
    let key = s3_keys::channel(channel, p);
    let bytes = store.get(&key).ok()??;
    let signed: Signed = serde_json::from_slice(&bytes).ok()?;
    let ptr: ChannelPointer = signed.verify(owners).ok()?;
    (ptr.channel == channel && ptr.platform == p).then_some(ptr.build)
}

/// What the channel looks like now, read only: the build each released platform's signed
/// pointer names (`None`: no pointer, or one that does not verify) and the history, live first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelState {
    pub live: Vec<(Platform, Option<String>)>,
    pub history: Vec<String>,
}

pub fn channel_state(store: &dyn ObjectStore, owners: &[OwnerKey], channel: &str) -> Result<ChannelState> {
    check_id("channel", channel)?;
    let live = Platform::RELEASED.iter().map(|&p| (p, pointed_build_for(store, owners, channel, p))).collect();
    Ok(ChannelState { live, history: read_history(store, channel)?.builds })
}

fn check_keep(keep: usize) -> Result<()> {
    if keep == 0 {
        bail!("keep must be at least 1 (the live build)");
    }
    Ok(())
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PruneReport {
    /// Keys deleted (or, in a dry run, that would be deleted).
    pub deleted: Vec<String>,
    /// Packs that remain: those of every kept build.
    pub kept_packs: usize,
    /// The builds that stay in the store, the live one first.
    pub kept_builds: Vec<String>,
}

/// Owner rule (14.12.2026): S3 holds the live build and the builds the channel pointed at just
/// before it, `keep` in all, so a rollback is a flip back to one of them. Deletes
/// `builds/<other>/...` for every other build (published but never flipped to, or older) and
/// every `packs/...` object that no manifest of a kept build refers to.
/// Safety: the manifests of `keep_build` (the live one) must verify against `owners` (signature,
/// validity, build, platform, non-empty packs) and the `channel` pointers of all released
/// platforms must already name `keep_build`; otherwise nothing is deleted. The older kept
/// builds' manifests are only read for their pack lists (keeping more is always safe; a flip
/// back verifies them in full). Only `builds/` and `packs/` are ever listed, so `channels/`,
/// `launcher/` and `public/` are out of reach.
pub fn prune(
    store: &dyn ObjectStore,
    owners: &[OwnerKey],
    channel: &str,
    keep_build: &str,
    keep: usize,
    dry_run: bool,
) -> Result<PruneReport> {
    check_id("channel", channel)?;
    check_id("build", keep_build)?;
    check_keep(keep)?;
    for &p in Platform::RELEASED {
        let key = s3_keys::channel(channel, p);
        let bytes = store
            .get(&key)
            .with_context(|| format!("reading {key}"))?
            .with_context(|| format!("{key} does not exist; refusing to prune"))?;
        let signed: Signed =
            serde_json::from_slice(&bytes).with_context(|| format!("parsing {key}"))?;
        let ptr: ChannelPointer =
            signed.verify(owners).with_context(|| format!("verifying {key}"))?;
        if ptr.build != keep_build || ptr.platform != p || ptr.channel != channel {
            bail!(
                "{key} names build {:?}, not {keep_build:?}; refusing to prune",
                ptr.build
            );
        }
    }
    let manifests = load_all(store, owners, keep_build)?;
    let history = read_history(store, channel)?;
    prune_checked(store, &manifests, &kept_builds(&history, keep_build, keep), dry_run)
}

/// The pack keys an older kept build's manifests name, read without verifying them. A missing
/// or unreadable manifest names nothing (that build cannot be flipped back to anyway).
fn packs_of_kept(store: &dyn ObjectStore, build: &str) -> Result<Vec<String>> {
    let mut out = Vec::new();
    for &p in Platform::RELEASED {
        let key = s3_keys::manifest(build, p);
        let Some(bytes) = store.get(&key).with_context(|| format!("reading {key}"))? else {
            continue;
        };
        let manifest = serde_json::from_slice::<Signed>(&bytes)
            .ok()
            .and_then(|s| STANDARD.decode(&s.payload).ok())
            .and_then(|payload| serde_json::from_slice::<Manifest>(&payload).ok());
        match manifest {
            Some(m) => out.extend(m.packs.iter().map(|pk| s3_keys::pack(&pk.id))),
            None => eprintln!("warning: {key} is unreadable; build {build} cannot be rolled back to"),
        }
    }
    Ok(out)
}

/// `manifests` are the live build's, verified; `kept[0]` is the live build.
fn prune_checked(
    store: &dyn ObjectStore,
    manifests: &[Manifest],
    kept: &[String],
    dry_run: bool,
) -> Result<PruneReport> {
    let keep_build = &kept[0];
    let mut referenced: HashSet<String> = HashSet::new();
    for m in manifests {
        for pk in &m.packs {
            referenced.insert(s3_keys::pack(&pk.id));
        }
    }
    if referenced.is_empty() {
        bail!("no packs referenced by build {keep_build}; refusing to prune");
    }
    for older in &kept[1..] {
        referenced.extend(packs_of_kept(store, older)?);
    }

    let keep_prefixes: Vec<String> = kept.iter().map(|b| format!("builds/{b}/")).collect();
    let mut doomed: Vec<String> = Vec::new();
    for k in store.list("builds/")? {
        if !keep_prefixes.iter().any(|p| k.starts_with(p.as_str())) {
            doomed.push(k);
        }
    }
    let mut kept_packs = 0;
    for k in store.list("packs/")? {
        if referenced.contains(&k) {
            kept_packs += 1;
        } else {
            doomed.push(k);
        }
    }
    if !dry_run {
        for k in &doomed {
            store.delete(k).with_context(|| format!("deleting {k}"))?;
        }
    }
    Ok(PruneReport { deleted: doomed, kept_packs, kept_builds: kept.to_vec() })
}

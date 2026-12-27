use crate::store::ObjectStore;
use anyhow::{Context, Result, bail};
use base64::{Engine, engine::general_purpose::STANDARD};
use dist_format::{
    ChannelPointer, FileEntry, Manifest, PackEntry, Platform, Signed, SourceFile, plan_packs, s3_keys,
    sha256_file, sha256_hex, sign, write_pack,
};
use ed25519_dalek::SigningKey;
use rayon::prelude::*;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

/// How many packs are compressed (and held in memory) at once.
const BATCH: usize = 8;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BuildReport {
    pub packs_uploaded: usize,
    pub packs_reused: usize,
    pub bytes_uploaded: u64,
}

struct Walked {
    path: String,
    abs: PathBuf,
}

/// Collects regular files with `/`-separated relative paths; anything else is an error.
fn walk(root: &Path) -> Result<Vec<Walked>> {
    fn rec(dir: &Path, rel: &str, out: &mut Vec<Walked>) -> Result<()> {
        for entry in std::fs::read_dir(dir).with_context(|| format!("reading {}", dir.display()))? {
            let entry = entry?;
            let name = entry.file_name();
            let name = name
                .to_str()
                .with_context(|| format!("non-utf8 file name in {}", dir.display()))?
                .to_string();
            let path = if rel.is_empty() { name } else { format!("{rel}/{name}") };
            let ft = entry.file_type()?;
            if ft.is_dir() {
                rec(&entry.path(), &path, out)?;
            } else if ft.is_file() {
                out.push(Walked { path, abs: entry.path() });
            } else {
                bail!("{} is not a regular file or directory (symlink?)", entry.path().display());
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    rec(root, "", &mut out)?;
    out.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(out)
}

fn is_exec(platform: Platform, path: &str) -> bool {
    let under_bin_with = |ext: &str| path.starts_with("bin/") && path.ends_with(ext);
    match platform {
        Platform::WindowsX64 => false,
        Platform::LinuxX64 => path == "bin/kubache" || under_bin_with(".so"),
        Platform::MacosArm64 => path == "bin/kubache" || under_bin_with(".dylib"),
    }
}

fn launch_path(platform: Platform) -> &'static str {
    match platform {
        Platform::WindowsX64 => "bin/kubache.exe",
        _ => "bin/kubache",
    }
}

/// A planned pack: no bytes yet. `key` identifies the content (paths + file hashes);
/// identical keys give identical pack bytes, so shared packs are compressed once.
struct PlannedPack {
    key: String,
    files: Vec<usize>,
}

/// Everything known about one platform before any pack is compressed.
struct PlatformPlan {
    platform: Platform,
    files: Vec<Walked>,
    hashed: Vec<(String, u64)>,
    packs: Vec<PlannedPack>,
}

fn plan_tree(platform: Platform, root: &Path) -> Result<PlatformPlan> {
    let files = walk(root)?;
    let hashed: Vec<(String, u64)> = files
        .par_iter()
        .map(|f| sha256_file(&f.abs).with_context(|| format!("hashing {}", f.abs.display())))
        .collect::<Result<_>>()?;
    let sources: Vec<SourceFile> = files
        .iter()
        .zip(&hashed)
        .map(|(f, (_, size))| SourceFile { path: f.path.clone(), size: *size })
        .collect();
    let packs = plan_packs(&sources)
        .into_iter()
        .map(|idxs| {
            let mut desc = String::new();
            for &i in &idxs {
                desc.push_str(&files[i].path);
                desc.push('\0');
                desc.push_str(&hashed[i].0);
                desc.push('\n');
            }
            PlannedPack { key: sha256_hex(desc.as_bytes()), files: idxs }
        })
        .collect();
    Ok(PlatformPlan { platform, files, hashed, packs })
}

/// Builds the manifest; `ids` maps a planned pack key to its (pack id, pack size).
fn make_manifest(
    build: &str,
    plan: &PlatformPlan,
    ids: &HashMap<String, (String, u64)>,
) -> Manifest {
    let mut entries = Vec::with_capacity(plan.files.len());
    let mut packs: BTreeMap<String, u64> = BTreeMap::new();
    for pack in &plan.packs {
        let (id, size) = &ids[&pack.key];
        packs.insert(id.clone(), *size);
        for &i in &pack.files {
            let (sha, fsize) = &plan.hashed[i];
            entries.push(FileEntry {
                path: plan.files[i].path.clone(),
                size: *fsize,
                sha256: sha.clone(),
                exec: is_exec(plan.platform, &plan.files[i].path),
                pack: id.clone(),
            });
        }
    }
    entries.sort_by(|a, b| a.path.cmp(&b.path));
    Manifest {
        format: 1,
        build: build.to_string(),
        platform: plan.platform,
        launch: launch_path(plan.platform).to_string(),
        files: entries,
        packs: packs.into_iter().map(|(id, size)| PackEntry { id, size }).collect(),
    }
}

/// Packs every tree, uploads missing packs, then uploads the signed manifests.
/// Paths and launch files of all platforms are validated before the first upload;
/// manifests go last so none ever refers to a pack that is not there yet.
/// Pack bytes are held only for a bounded batch at a time.
/// Build ids that have manifests in the store, sorted.
pub fn list_builds(store: &dyn ObjectStore) -> Result<Vec<String>> {
    let mut ids: Vec<String> = store
        .list("builds/")
        .context("listing builds/")?
        .iter()
        .filter_map(|k| k.strip_prefix("builds/")?.split_once('/').map(|(id, _)| id.to_string()))
        .collect();
    ids.sort();
    ids.dedup();
    Ok(ids)
}

/// A published build is never overwritten in place: testers would get other files under the
/// same id, and the gate would keep accepting their tickets for a game server that runs
/// something else. Refused always when a channel pointer names `build` (it is live), and
/// unless `force` when its manifests exist. Checks only, uploads nothing.
fn check_build_slot(store: &dyn ObjectStore, build: &str, force: bool) -> Result<()> {
    for key in store.list("channels/").context("listing channels/")? {
        let bytes = store.get(&key).with_context(|| format!("reading {key}"))?.unwrap_or_default();
        // Only the build name matters here, so the signature is not checked: a pointer that
        // does not parse is a reason to stop, not to guess.
        let signed: Signed = serde_json::from_slice(&bytes).with_context(|| format!("parsing {key}"))?;
        let payload = STANDARD.decode(&signed.payload).with_context(|| format!("decoding {key}"))?;
        let ptr: ChannelPointer =
            serde_json::from_slice(&payload).with_context(|| format!("parsing {key} payload"))?;
        if ptr.build == build {
            bail!(
                "build {build} is live ({key} points at it); publishing it again would change what testers \
                 install without a flip. Publish under a new build id"
            );
        }
    }
    let existing = store.list(&format!("builds/{build}/")).context("listing builds/")?;
    if !existing.is_empty() && !force {
        bail!(
            "build {build} already exists in the store ({}); pick a new build id, or pass --force to \
             overwrite this unreleased build",
            existing.join(", ")
        );
    }
    Ok(())
}

pub fn publish_build(
    store: &dyn ObjectStore,
    signer: &SigningKey,
    key_id: &str,
    build: &str,
    trees: &[(Platform, PathBuf)],
    force: bool,
) -> Result<BuildReport> {
    crate::check_id("build", build)?;
    let mut seen_platforms = HashSet::new();
    for (p, _) in trees {
        if !Platform::RELEASED.contains(p) {
            bail!("platform {} is not released yet; only released platforms are published", p.as_str());
        }
        if !seen_platforms.insert(*p) {
            bail!("platform {} given more than once", p.as_str());
        }
    }

    // Pass 1: hashes and plans only. Validate with the pack keys standing in for ids
    // (both are 64 lowercase hex), so a bad tree fails before anything is compressed
    // or uploaded.
    let plans: Vec<PlatformPlan> = trees
        .iter()
        .map(|(p, dir)| {
            plan_tree(*p, dir)
                .with_context(|| format!("planning {} from {}", p.as_str(), dir.display()))
        })
        .collect::<Result<_>>()?;
    for plan in &plans {
        let placeholder: HashMap<String, (String, u64)> =
            plan.packs.iter().map(|p| (p.key.clone(), (p.key.clone(), 0))).collect();
        make_manifest(build, plan, &placeholder)
            .validate()
            .with_context(|| format!("manifest for {} is invalid", plan.platform.as_str()))?;
    }
    check_build_slot(store, build, force)?;

    // Unique packs across platforms, by content key.
    let mut unique: BTreeMap<&str, Vec<(String, PathBuf)>> = BTreeMap::new();
    for plan in &plans {
        for pack in &plan.packs {
            unique.entry(pack.key.as_str()).or_insert_with(|| {
                pack.files
                    .iter()
                    .map(|&i| (plan.files[i].path.clone(), plan.files[i].abs.clone()))
                    .collect()
            });
        }
    }
    let unique: Vec<(&str, Vec<(String, PathBuf)>)> = unique.into_iter().collect();

    // Pass 2: compress in bounded batches, upload, drop the bytes.
    let mut ids: HashMap<String, (String, u64)> = HashMap::new();
    let mut handled: HashSet<String> = HashSet::new();
    let mut report = BuildReport::default();
    for batch in unique.chunks(BATCH) {
        let built: Vec<(String, Vec<u8>)> = batch
            .par_iter()
            .map(|(key, entries)| {
                let bytes = write_pack(entries).context("writing pack")?;
                Ok((key.to_string(), bytes))
            })
            .collect::<Result<_>>()?;
        for (pack_key, bytes) in built {
            let id = sha256_hex(&bytes);
            ids.insert(pack_key, (id.clone(), bytes.len() as u64));
            if !handled.insert(id.clone()) {
                continue;
            }
            let key = s3_keys::pack(&id);
            if store.exists(&key).with_context(|| format!("checking {key}"))? {
                report.packs_reused += 1;
            } else {
                store.put(&key, &bytes, false).with_context(|| format!("uploading {key}"))?;
                report.packs_uploaded += 1;
                report.bytes_uploaded += bytes.len() as u64;
            }
        }
    }

    for plan in &plans {
        let manifest = make_manifest(build, plan, &ids);
        manifest
            .validate()
            .with_context(|| format!("manifest for {} is invalid", plan.platform.as_str()))?;
        let json = serde_json::to_vec(&sign(&manifest, signer, key_id))?;
        let key = s3_keys::manifest(build, plan.platform);
        store.put(&key, &json, false).with_context(|| format!("uploading {key}"))?;
    }
    Ok(report)
}

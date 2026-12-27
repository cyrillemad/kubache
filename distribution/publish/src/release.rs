use crate::store::ObjectStore;
use anyhow::{Context, Result, bail};
use base64::{Engine, engine::general_purpose::STANDARD};
use dist_format::{LauncherRelease, Platform, ReleaseFile, Signed, s3_keys, sha256_hex, sign};
use ed25519_dalek::SigningKey;
use semver::Version;
use std::collections::BTreeMap;
use std::path::PathBuf;

/// The version to publish. `package.py` writes `VERSION` (the crate version the binary was
/// built as, which it reports as its own) next to each launcher file. When such files exist
/// they decide: every launcher file must have one, they must agree, and `cli` may only repeat
/// them. Without any, `cli` is required. A launcher published under another version than its
/// binary's would update every tester again and again; a file without `VERSION` next to it
/// while others have one was not (re)built by `package.py` and may be an old binary.
pub fn launcher_version(cli: Option<&str>, files: &[(Platform, PathBuf)]) -> Result<String> {
    let mut found: Vec<(PathBuf, String)> = Vec::new();
    let mut missing: Vec<&PathBuf> = Vec::new();
    for (_, path) in files {
        let vf = path.parent().map_or_else(|| PathBuf::from("VERSION"), |d| d.join("VERSION"));
        match std::fs::read_to_string(&vf) {
            Ok(s) => found.push((vf, s.trim().to_string())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => missing.push(path),
            Err(e) => return Err(e).with_context(|| format!("reading {}", vf.display())),
        }
    }
    let Some((first_file, first)) = found.first().cloned() else {
        return cli.map(str::to_string).with_context(|| {
            "no --version given and no VERSION file next to the launcher files (package.py writes it)".to_string()
        });
    };
    if let Some(path) = missing.first() {
        bail!(
            "{} says {first}, but there is no VERSION next to {}: package.py did not build that file, \
             it may be an old binary; rerun package.py for every platform",
            first_file.display(),
            path.display()
        );
    }
    for (f, v) in &found {
        if *v != first {
            bail!("{} says {first} but {} says {v}: rebuild both with package.py", first_file.display(), f.display());
        }
    }
    if let Some(c) = cli
        && c != first
    {
        bail!(
            "--version {c} does not match {} ({first}): the binary reports {first}; bump the version in \
             distribution/Cargo.toml and rerun package.py, or drop --version",
            first_file.display()
        );
    }
    Ok(first)
}

/// Publishes a launcher version for every released platform (`Platform::RELEASED`), then removes the files of
/// every other version. `latest.json` is written only after all files are uploaded.
pub fn publish_launcher(
    store: &dyn ObjectStore,
    signer: &SigningKey,
    key_id: &str,
    version: &str,
    min: &str,
    files: &[(Platform, PathBuf)],
) -> Result<()> {
    crate::check_id("launcher version", version)?;
    crate::check_id("launcher min version", min)?;
    let v = Version::parse(version).with_context(|| format!("bad version {version:?}"))?;
    let m = Version::parse(min).with_context(|| format!("bad min version {min:?}"))?;
    if m > v {
        bail!("min version {min} is above the published version {version}");
    }
    let mut by_platform: BTreeMap<Platform, &PathBuf> = BTreeMap::new();
    for (p, path) in files {
        if by_platform.insert(*p, path).is_some() {
            bail!("platform {} given more than once", p.as_str());
        }
    }
    for p in by_platform.keys() {
        if !Platform::RELEASED.contains(p) {
            bail!("platform {} is not released yet; only released platforms are published", p.as_str());
        }
    }
    for &p in Platform::RELEASED {
        if !by_platform.contains_key(&p) {
            bail!("launcher file for {} is missing: all released platforms are required", p.as_str());
        }
    }

    let mut release_files = BTreeMap::new();
    let mut blobs = Vec::new();
    for (p, path) in &by_platform {
        let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .with_context(|| format!("bad file name {}", path.display()))?;
        let key = s3_keys::launcher_file(*p, version, name);
        release_files.insert(
            *p,
            ReleaseFile { key: key.clone(), sha256: sha256_hex(&bytes), size: bytes.len() as u64 },
        );
        blobs.push((key, bytes));
    }

    // A published version is immutable: same version with other bytes is a mistake.
    if let Some(raw) = store.get(s3_keys::LATEST).context("reading launcher/latest.json")? {
        let signed: Signed =
            serde_json::from_slice(&raw).context("parsing launcher/latest.json")?;
        let payload = STANDARD.decode(&signed.payload).context("decoding launcher/latest.json")?;
        let old: LauncherRelease =
            serde_json::from_slice(&payload).context("parsing launcher/latest.json payload")?;
        if old.latest == version {
            for (p, rf) in &release_files {
                if old.files.get(p).map(|o| o.sha256.as_str()) != Some(rf.sha256.as_str()) {
                    bail!(
                        "launcher {version} is already published with a different hash for {}; bump the version",
                        p.as_str()
                    );
                }
            }
        }
    }

    for (key, bytes) in &blobs {
        store.put(key, bytes, false).with_context(|| format!("uploading {key}"))?;
    }
    let doc = LauncherRelease {
        format: 1,
        latest: version.to_string(),
        min: min.to_string(),
        files: release_files,
    };
    let json = serde_json::to_vec(&sign(&doc, signer, key_id))?;
    store.put(s3_keys::LATEST, &json, false).context("uploading launcher/latest.json")?;

    let keep: Vec<&str> = blobs.iter().map(|(k, _)| k.as_str()).collect();
    for p in Platform::ALL {
        for k in store.list(&format!("launcher/{}/", p.as_str()))? {
            if !keep.contains(&k.as_str()) {
                store.delete(&k).with_context(|| format!("deleting {k}"))?;
            }
        }
    }
    Ok(())
}

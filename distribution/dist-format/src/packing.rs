//! Deterministic tar.zst packs: grouping rule, writer and a hardened reader.

use crate::FormatError;
use crate::manifest::path_is_safe;
use std::collections::{BTreeMap, HashSet};
use std::fs::File;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

pub const LARGE_FILE: u64 = 1_048_576;
pub const PACK_LIMIT: u64 = 33_554_432;

pub struct SourceFile {
    pub path: String,
    pub size: u64,
}

/// Group key: first two components of the parent directory.
fn group_key(path: &str) -> String {
    let mut parts: Vec<&str> = path.split('/').collect();
    parts.pop(); // file name
    parts.truncate(2);
    parts.join("/")
}

/// Splits files into packs; returns indices into `files`, per pack.
pub fn plan_packs(files: &[SourceFile]) -> Vec<Vec<usize>> {
    let mut order: Vec<usize> = (0..files.len()).collect();
    order.sort_by(|&a, &b| files[a].path.cmp(&files[b].path));

    let mut packs: Vec<Vec<usize>> = Vec::new();
    // group key -> (index of the group's current pack in `packs`, its byte total)
    let mut open: BTreeMap<String, (usize, u64)> = BTreeMap::new();
    for i in order {
        let f = &files[i];
        if f.size >= LARGE_FILE {
            packs.push(vec![i]);
            continue;
        }
        let key = group_key(&f.path);
        match open.get_mut(&key) {
            Some((idx, total)) if *total + f.size <= PACK_LIMIT => {
                packs[*idx].push(i);
                *total += f.size;
            }
            _ => {
                packs.push(vec![i]);
                open.insert(key, (packs.len() - 1, f.size));
            }
        }
    }
    packs
}

/// Builds a reproducible tar.zst: same input files give the same bytes.
/// zstd level 10, single-threaded (the default), no checksum.
pub fn write_pack(entries: &[(String, PathBuf)]) -> io::Result<Vec<u8>> {
    let mut sorted: Vec<&(String, PathBuf)> = entries.iter().collect();
    sorted.sort_by(|a, b| a.0.cmp(&b.0));

    let mut enc = zstd::stream::write::Encoder::new(Vec::new(), 10)?;
    enc.include_checksum(false)?;
    {
        let mut tar = tar::Builder::new(&mut enc);
        for (rel, abs) in sorted {
            let file = File::open(abs)?;
            let mut h = tar::Header::new_gnu();
            h.set_entry_type(tar::EntryType::Regular);
            h.set_size(file.metadata()?.len());
            h.set_mode(0o644);
            h.set_mtime(0);
            h.set_uid(0);
            h.set_gid(0);
            h.set_username("")?;
            h.set_groupname("")?;
            tar.append_data(&mut h, rel, file)?;
        }
        tar.finish()?;
    }
    enc.finish()
}

fn bad(e: impl std::fmt::Display) -> FormatError {
    FormatError::BadPack(e.to_string())
}

/// Extracts only `wanted` paths into `out_dir`. Every entry is validated, wanted or
/// not: an unsafe path or anything but a regular file fails the whole pack.
pub fn read_pack(
    bytes: &[u8],
    wanted: &HashSet<String>,
    out_dir: &Path,
) -> Result<Vec<String>, FormatError> {
    let dec = zstd::stream::read::Decoder::new(bytes).map_err(bad)?;
    let mut ar = tar::Archive::new(dec);
    let mut done = Vec::new();
    for entry in ar.entries().map_err(bad)? {
        let mut entry = entry.map_err(bad)?;
        let raw = entry.path_bytes().into_owned();
        let path = String::from_utf8(raw).map_err(|e| {
            FormatError::UnsafePath(String::from_utf8_lossy(e.as_bytes()).into_owned())
        })?;
        if !path_is_safe(&path) {
            return Err(FormatError::UnsafePath(path));
        }
        if entry.header().entry_type() != tar::EntryType::Regular {
            return Err(FormatError::NonRegularEntry(path));
        }
        if !wanted.contains(&path) {
            continue;
        }
        let dest = path.split('/').fold(out_dir.to_path_buf(), |p, c| p.join(c));
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent).map_err(bad)?;
        }
        let mut f = File::create(&dest).map_err(bad)?;
        io::copy(&mut entry, &mut f).map_err(bad)?;
        f.flush().map_err(bad)?;
        done.push(path);
    }
    Ok(done)
}

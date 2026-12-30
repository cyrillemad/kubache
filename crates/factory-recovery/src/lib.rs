//! Anvil adapter for the factory redo log. Only for a locked world before
//! publication of its SaveDir. This does not authorize edits to live chunks.
#![forbid(unsafe_code)]

use factory::math::exchange::{self, Column, Exchange, Image, Storage};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};
use sunrise_core::nbt::NamedTag;
use sunrise_sim::save::{
    SaveDir,
    column_recovery::{self, JOURNAL_DIR},
};

pub mod press;
mod slots;
pub use slots::{Change, Material};

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "invalid or conflicting factory column exchange",
    )
}
fn failure(e: impl std::fmt::Display) -> io::Error {
    io::Error::other(e.to_string())
}

pub fn install() {
    column_recovery::install(replay);
}

fn directory(save: &SaveDir) -> io::Result<PathBuf> {
    let path = save.root.join(JOURNAL_DIR);
    if !fs::symlink_metadata(&path)?.is_dir() {
        return Err(invalid());
    }
    Ok(path)
}

// The revision namespace is unique to one exclusive interval. Do not write
// private revision tags into chunks (the normal encoder may drop them).
struct Epoch([u8; 16]);

impl Epoch {
    fn create(dir: &Path) -> io::Result<Self> {
        if dir.join("pending.wal").try_exists()? {
            return Err(invalid());
        }
        let mut bytes = [0; 16];
        getrandom::fill(&mut bytes).map_err(failure)?;
        let path = dir.join("epoch");
        // An interruption before intent publication may leave only the epoch.
        if path.try_exists()? {
            fs::remove_file(&path)?;
        }
        let mut f = File::create_new(path)?;
        f.write_all(&bytes)?;
        f.sync_all()?;
        #[cfg(unix)]
        File::open(dir)?.sync_all()?;
        Ok(Self(bytes))
    }
    fn read(dir: &Path) -> io::Result<Self> {
        let path = dir.join("epoch");
        let meta = fs::symlink_metadata(&path)?;
        if !meta.is_file() || meta.len() != 16 {
            return Err(invalid());
        }
        let mut bytes = [0; 16];
        File::open(path)?.read_exact(&mut bytes)?;
        Ok(Self(bytes))
    }
    fn scope(&self, dimension: &str) -> String {
        format!("slot-v1/{dimension}/{:032x}", u128::from_le_bytes(self.0))
    }
    fn version(&self) -> u64 {
        u64::from_le_bytes(self.0[..8].try_into().unwrap()) >> 1
    }
}

struct Participant {
    before: (NamedTag, Image),
    after: (NamedTag, Image),
}

struct Columns<'a> {
    save: &'a mut SaveDir,
    version: u64,
    plan: BTreeMap<Column, Participant>,
}

impl<'a> Columns<'a> {
    fn new(save: &'a mut SaveDir, epoch: &Epoch) -> Self {
        Self {
            save,
            version: epoch.version(),
            plan: BTreeMap::new(),
        }
    }
}

impl Storage for Columns<'_> {
    fn validate(&mut self, changes: &BTreeMap<Column, (Image, Image)>) -> io::Result<()> {
        self.plan.clear();
        if changes
            .values()
            .any(|(a, _)| a.data.starts_with(press::MAGIC))
        {
            return press::validate(self, changes);
        }
        let mut balance = BTreeMap::new();
        for (&c, (a, b)) in changes {
            if a.revision != self.version || b.revision != self.version + 1 {
                return Err(invalid());
            }
            let (edit, old, new) = Change::decode(c, &a.data, &b.data)?;
            *balance.entry(edit.material).or_insert(0i64) +=
                i64::from(edit.after) - i64::from(edit.before);
            self.plan.insert(
                c,
                Participant {
                    before: (old, a.clone()),
                    after: (new, b.clone()),
                },
            );
        }
        if balance.values().any(|&v| v != 0) {
            return Err(invalid());
        }
        Ok(())
    }

    fn read_only(&self, c: Column) -> bool {
        self.plan.get(&c).is_some_and(|p| p.before.0 == p.after.0)
    }

    fn read_durable(&mut self, c: Column) -> io::Result<Image> {
        let pair = self.plan.get(&c).ok_or_else(invalid)?;
        let actual = self.save.read_exclusive_column(c).map_err(failure)?;
        // Compare complete NBT values independently of compound iteration order.
        for (tag, image) in [&pair.before, &pair.after] {
            if actual == *tag {
                return Ok(image.clone());
            }
        }
        Err(invalid())
    }

    fn replace(&mut self, c: Column, old: &Image, new: &Image) -> io::Result<()> {
        let pair = self.plan.get(&c).ok_or_else(invalid)?;
        if *old != pair.before.1 || *new != pair.after.1 {
            return Err(invalid());
        }
        self.save
            .replace_exclusive_column(c, &pair.before.0, &pair.after.0)
            .map_err(failure)?;
        #[cfg(test)]
        tests::interrupt_after_write();
        Ok(())
    }
}

fn begin(save: &SaveDir) -> io::Result<(PathBuf, Epoch)> {
    let dir = save.root.join(JOURNAL_DIR);
    if !dir.try_exists()? {
        fs::create_dir(&dir)?;
    }
    let dir = directory(save)?;
    let epoch = Epoch::create(&dir)?;
    Ok((dir, epoch))
}

fn prepare(save: &mut SaveDir, dimension: &str, changes: &[Change]) -> io::Result<()> {
    if dimension.is_empty() || changes.len() < 2 {
        return Err(invalid());
    }
    let (dir, epoch) = begin(save)?;
    let mut tx = Exchange::new(epoch.scope(dimension));
    for edit in changes {
        let c = edit.column();
        let base = save.read_exclusive_column(c).map_err(failure)?;
        let data = edit.encode(&base)?;
        let mut next = data.clone();
        next[0] = edit.after;
        tx.add(
            c,
            Image {
                revision: epoch.version(),
                data,
            },
            next,
        )?;
    }
    tx.prepare(&dir, &mut Columns::new(save, &epoch))
}

fn replay(save: &mut SaveDir, dimension: &str) -> io::Result<usize> {
    let dir = directory(save)?;
    if !fs::symlink_metadata(dir.join("pending.wal"))?.is_file() {
        return Err(invalid());
    }
    let epoch = Epoch::read(&dir)?;
    let n = exchange::recover(
        &dir,
        &epoch.scope(dimension),
        &mut Columns::new(save, &epoch),
    )?;
    fs::remove_file(dir.join("epoch"))?;
    Ok(n)
}

/// Commit under the world lock before sharing this directory. On any failure
/// abort opening the level. Never resubmit the same operation as a retry.
pub fn transfer(save: &mut SaveDir, dimension: &str, changes: &[Change]) -> io::Result<usize> {
    prepare(save, dimension, changes)?;
    replay(save, dimension)
}

#[cfg(test)]
mod tests;

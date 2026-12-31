//! Redo log for one exclusively owned world/dimension shard. A successful
//! prepare is the decision to commit. No participants may tick or be exposed
//! until recover succeeds. A level-save notification is not a receipt.
use std::{
    collections::BTreeMap,
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    path::Path,
};

pub type Column = [i32; 2];
const MAGIC: &[u8; 8] = b"KUBWAL01";
const MAX: usize = 16 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    pub revision: u64,
    pub data: Vec<u8>,
}

/// The caller must fence ordinary writes and reads for the entire group.
/// Reads must return the durable image, including a non-reused revision.
/// Replacement must be atomic, conditional on the old revision and bytes,
/// and durable before returning. An error may mean an uncertain outcome.
pub trait Storage {
    /// Check application-specific invariants across the entire batch before
    /// any participant is written, including on restart.
    fn validate(&mut self, _changes: &BTreeMap<Column, (Image, Image)>) -> io::Result<()> {
        Ok(())
    }
    /// An unchanged participant still guards the group (e.g. a belt segment).
    /// It must always match the original image, even after commit.
    fn read_only(&self, _c: Column) -> bool {
        false
    }
    fn read_durable(&mut self, c: Column) -> io::Result<Image>;
    fn replace(&mut self, c: Column, old: &Image, new: &Image) -> io::Result<()>;
}

#[derive(Debug, PartialEq, Eq)]
pub struct Exchange {
    scope: String,
    changes: BTreeMap<Column, (Image, Image)>,
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid factory exchange")
}
fn conflict() -> io::Error {
    io::Error::other("factory exchange requires reconciliation")
}

impl Exchange {
    pub fn new(scope: String) -> Self {
        Self {
            scope,
            changes: BTreeMap::new(),
        }
    }
    pub fn add(&mut self, c: Column, old: Image, data: Vec<u8>) -> io::Result<()> {
        if self.changes.contains_key(&c) || old.data == data {
            return Err(invalid());
        }
        let revision = old.revision.checked_add(1).ok_or_else(invalid)?;
        self.changes.insert(c, (old, Image { revision, data }));
        Ok(())
    }
    pub fn columns(&self) -> impl Iterator<Item = Column> + '_ {
        self.changes.keys().copied()
    }

    pub fn encode(&self) -> io::Result<Vec<u8>> {
        if self.scope.is_empty() || self.changes.len() < 2 {
            return Err(invalid());
        }
        let mut b = MAGIC.to_vec();
        fn blob(b: &mut Vec<u8>, v: &[u8]) -> io::Result<()> {
            if b.len().saturating_add(v.len()) > MAX - 8 {
                return Err(invalid());
            }
            b.extend((v.len() as u32).to_le_bytes());
            b.extend(v);
            Ok(())
        }
        blob(&mut b, self.scope.as_bytes())?;
        for ([x, z], (old, new)) in &self.changes {
            b.extend(x.to_le_bytes());
            b.extend(z.to_le_bytes());
            b.extend(old.revision.to_le_bytes());
            blob(&mut b, &old.data)?;
            blob(&mut b, &new.data)?;
        }
        b.extend(crc(&b).to_le_bytes());
        Ok(b)
    }

    pub fn decode(bytes: &[u8], scope: &str) -> io::Result<Self> {
        if !(12..=MAX).contains(&bytes.len()) {
            return Err(invalid());
        }
        let (body, sum) = bytes.split_at(bytes.len() - 4);
        if crc(body).to_le_bytes() != sum {
            return Err(invalid());
        }
        let mut input = body.strip_prefix(MAGIC).ok_or_else(invalid)?;
        fn take<const N: usize>(r: &mut &[u8]) -> io::Result<[u8; N]> {
            let mut v = [0; N];
            r.read_exact(&mut v)?;
            Ok(v)
        }
        fn blob<'a>(r: &mut &'a [u8]) -> io::Result<&'a [u8]> {
            let n = u32::from_le_bytes(take(r)?) as usize;
            let (v, tail) = r.split_at_checked(n).ok_or_else(invalid)?;
            *r = tail;
            Ok(v)
        }
        if scope.is_empty() || blob(&mut input)? != scope.as_bytes() {
            return Err(invalid());
        }
        let mut tx = Self::new(scope.into());
        while !input.is_empty() {
            let c = [
                i32::from_le_bytes(take(&mut input)?),
                i32::from_le_bytes(take(&mut input)?),
            ];
            let revision = u64::from_le_bytes(take(&mut input)?);
            let data = blob(&mut input)?.to_vec();
            tx.add(c, Image { revision, data }, blob(&mut input)?.to_vec())?;
        }
        if tx.changes.len() < 2 {
            return Err(invalid());
        }
        Ok(tx)
    }

    /// Validate every participant before the first write, including after a crash.
    fn pending(&self, store: &mut impl Storage, preparing: bool) -> io::Result<Vec<Column>> {
        store.validate(&self.changes)?;
        let mut missing = Vec::new();
        for (&c, (old, new)) in &self.changes {
            let actual = store.read_durable(c)?;
            if &actual == old {
                if preparing || !store.read_only(c) {
                    missing.push(c);
                }
            } else if &actual != new || store.read_only(c) {
                return Err(conflict());
            }
        }
        Ok(missing)
    }

    /// The directory belongs to a single writer. Existing intent, including
    /// an interrupted write, blocks another exchange until reconciled.
    pub fn prepare(&self, dir: &Path, store: &mut impl Storage) -> io::Result<()> {
        let bytes = self.encode()?;
        if self.pending(store, true)?.len() != self.changes.len() {
            return Err(conflict());
        }
        let mut f = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(dir.join("pending.wal"))?;
        f.write_all(&bytes)?;
        f.sync_all()?;
        sync_directory(dir)
    }
}

/// Call before exposing any participant. Never delete on a failed write,
/// malformed record, missing column, stale revision, or incomplete readback.
pub fn recover(dir: &Path, scope: &str, store: &mut impl Storage) -> io::Result<usize> {
    let path = dir.join("pending.wal");
    let file = match File::open(&path) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound && dir.is_dir() => return Ok(0),
        Err(e) => return Err(e),
    };
    let mut bytes = Vec::new();
    file.take(MAX as u64 + 1).read_to_end(&mut bytes)?;
    let tx = Exchange::decode(&bytes, scope)?;
    let missing = tx.pending(store, false)?;
    for &c in &missing {
        let (old, new) = &tx.changes[&c];
        store.replace(c, old, new)?;
    }
    if !tx.pending(store, false)?.is_empty() {
        return Err(conflict());
    }
    std::fs::remove_file(path)?;
    sync_directory(dir)?;
    Ok(missing.len())
}

fn sync_directory(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    File::open(dir)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = dir; // no portable directory fsync; process restart only
    Ok(())
}

// CRC-32 for torn writes, not authentication.
fn crc(b: &[u8]) -> u32 {
    let mut c = !0u32;
    for &v in b {
        c ^= u32::from(v);
        for _ in 0..8 {
            c = (c >> 1) ^ (0xedb88320 & 0u32.wrapping_sub(c & 1));
        }
    }
    !c
}

#[cfg(test)]
mod tests;

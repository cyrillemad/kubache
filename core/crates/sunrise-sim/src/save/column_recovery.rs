//! Exclusive access to existing Anvil records before a level is shared.
//! The caller owns the world lock. No streamer, generator or mod callback
//! may publish a save directory until its pending recovery has succeeded.
use super::*;

pub const JOURNAL_DIR: &str = "kubache-factory";
type Handler = fn(&mut SaveDir, &str) -> std::io::Result<usize>;
static HANDLER: OnceLock<Handler> = OnceLock::new();

pub fn install(handler: Handler) {
    HANDLER
        .set(handler)
        .expect("duplicate column recovery handler");
}

impl SaveDir {
    pub fn recover_before_streaming(&mut self, dimension: &str) -> Result<usize> {
        let path = self.root.join(JOURNAL_DIR).join("pending.wal");
        match fs::symlink_metadata(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
            Err(e) => return Err(e.into()),
            Ok(m) if !m.is_file() => return Err("invalid column journal".into()),
            Ok(_) => {}
        }
        let handler = HANDLER
            .get()
            .ok_or("unfinished column exchange requires a recovery-enabled build")?;
        let n = handler(self, dimension)?;
        if path.try_exists()? {
            return Err("column recovery did not retire the journal".into());
        }
        Ok(n)
    }

    /// The pending map can still contain a refused record. Read the actual
    /// region file after the queue drains, never the gameplay snapshot.
    pub fn read_exclusive_column(&mut self, [x, z]: [i32; 2]) -> Result<NamedTag> {
        self.flush()?;
        if self
            .pending
            .lock()
            .map_err(|_| "pending writes poisoned")?
            .contains_key(&(Folder::Region, x, z))
        {
            return Err("unresolved pending column".into());
        }
        region::read_region_record_readonly(self.region_storage(Folder::Region), x, z)?
            .ok_or_else(|| "missing recovery column".into())
    }

    /// Only complete, already encoded records can be replayed. Never invoke
    /// gameplay save callbacks twice or create an absent column.
    pub fn replace_exclusive_column(
        &mut self,
        c: [i32; 2],
        old: &NamedTag,
        new: &NamedTag,
    ) -> Result<()> {
        let [x, z] = c;
        for tag in [old, new] {
            if tag.tag.get("xPos") != Some(&Tag::Int(x))
                || tag.tag.get("zPos") != Some(&Tag::Int(z))
            {
                return Err("column coordinates disagree".into());
            }
        }
        if self.read_exclusive_column(c)? != *old {
            return Err("column changed before replacement".into());
        }
        let failures = self.record_save_failures();
        self.write_records("region", vec![((x, z), Some(new.clone()))], true)?;
        if self.record_save_failures() != failures || self.read_exclusive_column(c)? != *new {
            return Err("column replacement not confirmed on disk".into());
        }
        Ok(())
    }
}

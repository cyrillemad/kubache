//! Front F2 (saving) owns this directory: the codec of the `create:belts` chunk attachment and
//! reading the old `Inventory` key. Design 4.7; the glue side is `G/factory/persist.rs`.
//!
//! A column's belts are saved as a snapshot of each line: its controller, its direction flag and
//! its items by key string, count and position, with the rare fields a save must keep (turn,
//! insertion context, assembly progress). The shape of the line is not saved: the engine forms
//! the chain again from the segments' own saved data, and a second copy could only disagree.
//!
//! The snapshot is encoded only when the game saves the chunk, into the compact binary form of
//! [`codec`]. Plan: `docs/superpowers/plans/2026-12-13-factory-f2-save.md`.

mod codec;

pub use codec::{DecodeError, FORMAT, decode, encode};

use std::collections::BTreeMap;

use crate::ids::{Dir, ItemId, LineId, Pos};
use crate::journal::Record;
use crate::lines::{ItemView, NewItem};

/// The sequenced assembly an item is in: the recipe and the step it is at.
#[derive(Clone, Debug, PartialEq)]
pub struct Assembly {
    pub id: String,
    pub step: u32,
}

/// One item stack of a saved line.
#[derive(Clone, Debug, PartialEq)]
pub struct SavedItem {
    /// The item key: the name plus `#` and the hex of all stack components (design 4.2).
    pub key: String,
    pub count: u8,
    /// Along the line, in blocks from its start.
    pub pos: f32,
    /// Across the line.
    pub side: f32,
    pub locked: bool,
    /// The turn it is drawn with.
    pub angle: i32,
    /// The segment it came onto the belt at, and the way it came from.
    pub inserted_at: i32,
    pub inserted_from: Option<Dir>,
    pub assembly: Option<Assembly>,
}

/// One saved line: the belt whose controller is `controller`.
#[derive(Clone, Debug, PartialEq)]
pub struct SavedLine {
    pub controller: Pos,
    /// `beltMovementPositive`: the way the items last moved along the line.
    pub positive: bool,
    /// From the start of the line.
    pub items: Vec<SavedItem>,
}

/// How many of each item key the lines hold.
pub fn totals(lines: &[SavedLine]) -> BTreeMap<&str, u64> {
    let mut out = BTreeMap::new();
    for item in lines.iter().flat_map(|l| &l.items) {
        *out.entry(item.key.as_str()).or_default() += u64::from(item.count);
    }
    out
}

impl SavedItem {
    /// What a save keeps of an item `Lines` shows, its key resolved. The rare fields `ItemView`
    /// does not carry yet (turn, insertion context, assembly) start empty.
    pub fn from_view(v: &ItemView, key: &str) -> Self {
        SavedItem {
            key: key.to_owned(),
            count: v.count,
            pos: v.pos,
            side: v.side,
            locked: v.locked,
            angle: 0,
            inserted_at: 0,
            inserted_from: None,
            assembly: None,
        }
    }

    /// The item to put back on a line, its key interned as `item`.
    pub fn to_new_item(&self, item: ItemId) -> NewItem {
        NewItem {
            item,
            count: self.count,
            pos: self.pos,
            side: self.side,
            from: None,
            tag: 0,
        }
    }
}

/// The lines a tick's journal changed, each once, in the order they first appear: their
/// controllers' columns are marked for the next save. Every record counts, `Speed` too (the
/// direction flag follows the speed's sign), and `Moved` as well: a column is marked once per
/// save however often it changes, and the snapshot is read at the save, so marking it costs no
/// more for moving items than for any other change.
pub fn lines_to_mark(records: &[Record]) -> Vec<LineId> {
    let mut out: Vec<LineId> = Vec::new();
    for r in records {
        let line = match r {
            Record::Inserted { line, .. }
            | Record::Removed { line, .. }
            | Record::CountChanged { line, .. }
            | Record::Locked { line, .. }
            | Record::Unlocked { line, .. }
            | Record::Speed { line, .. }
            | Record::Moved { line }
            | Record::Reshaped { line } => *line,
        };
        if !out.contains(&line) {
            out.push(line);
        }
    }
    out
}

#[cfg(test)]
mod tests;

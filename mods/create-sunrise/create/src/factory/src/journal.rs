//! The change journal of a tick (design 4.5). The core never compares copies: every operation
//! writes a record here when it happens, and saving, the network and the ledger read them.

use crate::ids::{ItemId, LineId, Uid};

/// Why an item left a line; the ledger balances by it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RemoveReason {
    /// Passed to another line inside the core.
    ToLine,
    /// Passed to the old path (depot, chute, funnel, machine, tunnel).
    ToWorld,
    /// Thrown off the end of the belt.
    Ejected,
    /// Consumed by a machine processing it.
    Processed,
    /// Taken out by a player, an arm or a funnel pulling from the belt.
    Extracted,
    /// Dropped because the belt was broken.
    Broken,
}

/// One change to a line.
#[derive(Clone, Debug, PartialEq)]
pub enum Record {
    Inserted {
        line: LineId,
        uid: Uid,
        item: ItemId,
        count: u8,
        pos: f32,
        /// The caller's opaque tag from `NewItem::tag` (0: none).
        tag: u32,
    },
    Removed {
        line: LineId,
        uid: Uid,
        reason: RemoveReason,
    },
    CountChanged {
        line: LineId,
        uid: Uid,
        count: u8,
    },
    Locked {
        line: LineId,
        uid: Uid,
        pos: f32,
    },
    Unlocked {
        line: LineId,
        uid: Uid,
        pos: f32,
    },
    Speed {
        line: LineId,
        speed: f32,
    },
    /// Items moved: saved lazily, positions at most once per 40 ticks; never sent to clients.
    Moved {
        line: LineId,
    },
    /// The line changed shape: clients get a whole snapshot of it. Also written last when a line
    /// is removed (empty or not): a snapshot of a line that is no longer live says it is gone.
    Reshaped {
        line: LineId,
    },
}

/// The records of one tick, in the order they happened.
#[derive(Default)]
pub struct Journal {
    pub records: Vec<Record>,
}

impl Journal {
    pub fn push(&mut self, r: Record) {
        self.records.push(r);
    }

    /// Takes all records out, oldest first.
    pub fn drain(&mut self) -> std::vec::Drain<'_, Record> {
        self.records.drain(..)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn journal_drains_in_order() {
        let mut j = Journal::default();
        let l = LineId {
            index: 0,
            generation: 0,
        };
        j.push(Record::Moved { line: l });
        j.push(Record::Reshaped { line: l });
        assert_eq!(
            j.drain().collect::<Vec<_>>(),
            vec![Record::Moved { line: l }, Record::Reshaped { line: l }]
        );
    }
}

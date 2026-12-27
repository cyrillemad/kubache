//! The conservation ledger (design 4.10): per item key, what came onto lines and what left them
//! by reason. Invariant on every tick: on lines now == at start + in − out.
//!
//! It knows lines only through the journal, so a change the core makes without journaling it
//! shows up as a difference at `check`.

use rustc_hash::FxHashMap;

use crate::ids::{ItemId, LineId, Uid};
use crate::journal::{Record, RemoveReason};
use crate::lines::Lines;

#[derive(Default)]
pub struct Ledger {
    balance: FxHashMap<ItemId, Balance>,
    /// Item and count of each live stack, since `Removed` and `CountChanged` name only the uid.
    held: FxHashMap<(LineId, Uid), (ItemId, u8)>,
}

#[derive(Default, Debug)]
struct Balance {
    at_start: u64,
    entered: u64,
    /// Indexed by `RemoveReason as usize`.
    left: [u64; 6],
    /// Taken off a stack that stayed (`CountChanged` down): to the world, a tunnel, a player.
    shrunk: u64,
    /// Added to a stack that stayed (`CountChanged` up).
    grown: u64,
}

impl Balance {
    fn expected(&self) -> i128 {
        let left: u64 = self.left.iter().sum();
        i128::from(self.at_start) + i128::from(self.entered) + i128::from(self.grown)
            - i128::from(left)
            - i128::from(self.shrunk)
    }
}

impl Ledger {
    /// Counts one journal record. A record about a stack the ledger never saw enter is ignored
    /// here and found by `check`.
    pub fn record(&mut self, r: &Record) {
        match *r {
            Record::Inserted {
                line,
                uid,
                item,
                count,
                ..
            } => {
                self.balance.entry(item).or_default().entered += u64::from(count);
                self.held.insert((line, uid), (item, count));
            }
            Record::Removed { line, uid, reason } => {
                if let Some((item, count)) = self.held.remove(&(line, uid)) {
                    self.balance.entry(item).or_default().left[reason as usize] += u64::from(count);
                }
            }
            Record::CountChanged { line, uid, count } => {
                if let Some((item, was)) = self.held.get_mut(&(line, uid)) {
                    let b = self.balance.entry(*item).or_default();
                    if count < *was {
                        b.shrunk += u64::from(*was - count);
                    } else {
                        b.grown += u64::from(count - *was);
                    }
                    *was = count;
                }
            }
            Record::Locked { .. }
            | Record::Unlocked { .. }
            | Record::Speed { .. }
            | Record::Moved { .. }
            | Record::Reshaped { .. } => {}
        }
    }

    /// What left lines for `reason`, of `item`.
    pub fn left(&self, item: ItemId, reason: RemoveReason) -> u64 {
        self.balance
            .get(&item)
            .map_or(0, |b| b.left[reason as usize])
    }

    /// Checks that what lies on `lines` now is what was there, plus what came in, minus what left,
    /// per key; and that every stack on the lines is one the journal put there, with its count.
    pub fn check(&self, lines: &Lines) -> Result<(), String> {
        let mut now: FxHashMap<ItemId, u64> = FxHashMap::default();
        let mut stacks = 0usize;
        for line in lines.live() {
            for v in lines.items(line) {
                // A zero-count input balances arithmetically, yet a recipe
                // could turn its surviving key into real products.
                if v.count == 0 {
                    return Err(format!("empty stack {:?} on {line:?}", v.uid));
                }
                stacks += 1;
                *now.entry(v.item).or_default() += u64::from(v.count);
                match self.held.get(&(line, v.uid)) {
                    Some(&(item, count)) if item == v.item && count == v.count => {}
                    Some(&(item, count)) => {
                        return Err(format!(
                            "{line:?} {:?}: on the line {:?}×{}, journaled {item:?}×{count}",
                            v.uid, v.item, v.count
                        ));
                    }
                    None => {
                        return Err(format!(
                            "{line:?} {:?}: {:?}×{} on the line was never journaled in",
                            v.uid, v.item, v.count
                        ));
                    }
                }
            }
        }
        if stacks != self.held.len() {
            return Err(format!(
                "{} stacks on lines, {} journaled live: one left without `Removed`",
                stacks,
                self.held.len()
            ));
        }
        for (item, b) in &self.balance {
            let on = i128::from(now.get(item).copied().unwrap_or(0));
            if on != b.expected() {
                return Err(format!(
                    "{item:?}: {on} on lines, the journal says {} ({b:?})",
                    b.expected()
                ));
            }
        }
        if let Some(item) = now.keys().find(|k| !self.balance.contains_key(k)) {
            return Err(format!("{item:?} on lines but never journaled in"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::{Dir, Slope};
    use crate::journal::Journal;
    use crate::lines::fake::Fake;
    use crate::lines::{LineShape, NewItem};
    use crate::surroundings::Ending;

    fn setup() -> (Lines, LineId, Journal, Ledger) {
        let mut lines = Lines::new();
        let l = lines.create(LineShape {
            controller: [0; 3],
            length: 5,
            facing: Dir::South,
            slope: Slope::Horizontal,
        });
        let ni = |item, count, pos| NewItem {
            item: ItemId(item),
            count,
            pos,
            side: 0.0,
            from: None,
            tag: 0,
        };
        lines.queue_insert(l, ni(1, 10, 1.0));
        lines.queue_insert(l, ni(2, 3, 3.0));
        let mut journal = Journal::default();
        lines.tick(&mut Fake::new(Ending::Blocked), &mut journal);
        let mut ledger = Ledger::default();
        for r in journal.drain() {
            ledger.record(&r);
        }
        (lines, l, journal, ledger)
    }

    #[test]
    fn ledger_rejects_an_empty_stack_even_when_the_journal_agrees() {
        let (mut lines, l, mut journal, mut ledger) = setup();
        lines.place(
            l,
            NewItem {
                item: ItemId(1),
                count: 0,
                pos: 0.5,
                side: 0.0,
                from: None,
                tag: 0,
            },
            &mut journal,
        );
        for r in journal.drain() {
            ledger.record(&r);
        }
        assert!(ledger.check(&lines).unwrap_err().contains("empty stack"));
    }

    #[test]
    fn ledger_balances_insert_extract_remove() {
        let (mut lines, l, mut journal, mut ledger) = setup();
        ledger.check(&lines).unwrap();
        let uid = lines.items(l).next().unwrap().uid;
        lines.extract(l, uid, 4, &mut journal);
        for r in journal.drain() {
            ledger.record(&r);
        }
        ledger.check(&lines).unwrap();
        lines.remove(l, &mut journal);
        for r in journal.drain() {
            ledger.record(&r);
        }
        ledger.check(&lines).unwrap();
        assert_eq!(ledger.left(ItemId(1), RemoveReason::Broken), 6);
        assert_eq!(ledger.left(ItemId(2), RemoveReason::Broken), 3);
    }

    #[test]
    fn ledger_catches_a_lost_item() {
        let (lines, l, _, mut ledger) = setup();
        // A `Removed` for a stack still on the line.
        let uid = lines.items(l).next().unwrap().uid;
        ledger.record(&Record::Removed {
            line: l,
            uid,
            reason: RemoveReason::Ejected,
        });
        assert!(ledger.check(&lines).is_err());
    }

    #[test]
    fn ledger_catches_an_unjournaled_count() {
        let (lines, l, _, mut ledger) = setup();
        let uid = lines.items(l).next().unwrap().uid;
        ledger.record(&Record::CountChanged {
            line: l,
            uid,
            count: 9,
        });
        let err = ledger.check(&lines).unwrap_err();
        assert!(err.contains("journaled"), "{err}");
    }
}

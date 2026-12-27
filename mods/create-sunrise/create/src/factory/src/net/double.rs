//! A small stand-in for the line store, until front F1's `Lines` lands: enough to drive the
//! publisher ([`View`]) and the client's copy ([`Store`]) in tests, on both sides.
//!
//! Its tick: each item moves `speed` toward the line's end (`length` going forward, 0 going
//! back), no closer than 1 block to the item ahead, a locked item stays; at the end the
//! `Surroundings` decide (the server's [`EjectAtEnd`] throws it off, the client's
//! [`super::HoldAtEnd`] keeps it there).

use super::replica::Store;
use super::server::View;
use crate::ids::{ItemId, LineId, Pos, Uid};
use crate::interner::Interner;
use crate::journal::{Journal, Record, RemoveReason};
use crate::lines::{ItemView, LineShape};
use crate::surroundings::{Ending, FunnelOnBelt, Points, Process, Surroundings, TunnelStep};

struct Line {
    shape: LineShape,
    speed: f32,
    /// Ordered by position.
    items: Vec<ItemView>,
}

pub struct TestLines {
    slots: Vec<Option<Line>>,
    generations: Vec<u32>,
    next_uid: u32,
    pub keys: Interner,
}

impl Default for TestLines {
    fn default() -> Self {
        Self::new()
    }
}

/// The server's surroundings in tests: every end throws items off; a locked item is held
/// until unlocked.
pub struct EjectAtEnd;

impl Surroundings for EjectAtEnd {
    fn ending(&mut self, _: LineId) -> Ending {
        Ending::Eject
    }
    fn insert_at_end(&mut self, _: LineId, _: &ItemView) -> u8 {
        0
    }
    fn process(&mut self, _: LineId, _: u8, item: &ItemView, locked: bool) -> Option<Process> {
        (locked || item.locked).then_some(Process::Hold)
    }
    fn eject(&mut self, _: LineId, _: &ItemView) {}
    fn tunnel(&mut self, _: LineId, _: u8, _: &ItemView) -> (TunnelStep, u8) {
        (TunnelStep::Pass, 0)
    }
    fn funnel(&mut self, _: LineId, _: u8) -> Option<FunnelOnBelt> {
        None
    }
    fn funnel_insert(&mut self, _: LineId, _: u8, _: &ItemView) -> u8 {
        0
    }
    fn points(&mut self, _: LineId) -> Points {
        Points {
            machines: u32::MAX,
            funnels: 0,
            tunnels: 0,
        }
    }
}

impl TestLines {
    /// A store whose item uids count from 0.
    pub fn new() -> Self {
        Self::with_uids_from(0)
    }

    /// A store whose item uids count from `first`: a client's, so tests see its own uids differ
    /// from the server's.
    pub fn with_uids_from(first: u32) -> Self {
        TestLines {
            slots: Vec::new(),
            generations: Vec::new(),
            next_uid: first,
            keys: Interner::new(),
        }
    }

    fn line(&self, id: LineId) -> Option<&Line> {
        let i = id.index as usize;
        (self.generations.get(i) == Some(&id.generation))
            .then(|| self.slots[i].as_ref())
            .flatten()
    }

    fn line_mut(&mut self, id: LineId) -> Option<&mut Line> {
        let i = id.index as usize;
        if self.generations.get(i) != Some(&id.generation) {
            return None;
        }
        self.slots[i].as_mut()
    }

    pub fn create(&mut self, shape: LineShape, _journal: &mut Journal) -> LineId {
        let line = Line {
            shape,
            speed: 0.0,
            items: Vec::new(),
        };
        match self.slots.iter().position(Option::is_none) {
            Some(i) => {
                self.slots[i] = Some(line);
                LineId {
                    index: i as u32,
                    generation: self.generations[i],
                }
            }
            None => {
                self.slots.push(Some(line));
                self.generations.push(0);
                LineId {
                    index: self.slots.len() as u32 - 1,
                    generation: 0,
                }
            }
        }
    }

    pub fn reshape(&mut self, line: LineId, shape: LineShape, journal: &mut Journal) {
        if let Some(l) = self.line_mut(line) {
            l.shape = shape;
            journal.push(Record::Reshaped { line });
        }
    }

    pub fn remove(&mut self, line: LineId, journal: &mut Journal) {
        let Some(l) = self.line(line) else { return };
        for i in &l.items {
            journal.push(Record::Removed {
                line,
                uid: i.uid,
                reason: RemoveReason::Broken,
            });
        }
        journal.push(Record::Reshaped { line });
        let i = line.index as usize;
        self.slots[i] = None;
        self.generations[i] += 1;
    }

    pub fn set_speed(&mut self, line: LineId, speed: f32, journal: &mut Journal) {
        if let Some(l) = self.line_mut(line) {
            l.speed = speed;
            journal.push(Record::Speed { line, speed });
        }
    }

    fn put(&mut self, line: LineId, mut item: ItemView) -> Uid {
        item.uid = Uid(self.next_uid);
        self.next_uid += 1;
        let l = self.line_mut(line).expect("live line");
        let at = l.items.partition_point(|i| i.pos <= item.pos);
        l.items.insert(at, item);
        item.uid
    }

    /// Puts an item on `line` now (the double has no queue): `Inserted`.
    pub fn insert(
        &mut self,
        line: LineId,
        item: ItemId,
        count: u8,
        pos: f32,
        side: f32,
        journal: &mut Journal,
    ) -> Uid {
        let uid = self.put(
            line,
            ItemView {
                uid: Uid(0),
                item,
                count,
                pos,
                side,
                locked: false,
            },
        );
        journal.push(Record::Inserted {
            line,
            uid,
            item,
            count,
            pos,
            tag: 0,
        });
        uid
    }

    /// Takes `amount` of item `uid`: `CountChanged`, or `Removed` when none is left.
    pub fn extract(&mut self, line: LineId, uid: Uid, amount: u8, journal: &mut Journal) {
        let Some(l) = self.line_mut(line) else { return };
        let Some(at) = l.items.iter().position(|i| i.uid == uid) else {
            return;
        };
        let left = l.items[at].count.saturating_sub(amount);
        if left == 0 {
            l.items.remove(at);
            journal.push(Record::Removed {
                line,
                uid,
                reason: RemoveReason::Extracted,
            });
        } else {
            l.items[at].count = left;
            journal.push(Record::CountChanged {
                line,
                uid,
                count: left,
            });
        }
    }

    /// Locks or unlocks item `uid` where it is: `Locked` / `Unlocked`.
    pub fn lock(&mut self, line: LineId, uid: Uid, locked: bool, journal: &mut Journal) {
        let Some(l) = self.line_mut(line) else { return };
        let Some(i) = l.items.iter_mut().find(|i| i.uid == uid) else {
            return;
        };
        i.locked = locked;
        let pos = i.pos;
        journal.push(if locked {
            Record::Locked { line, uid, pos }
        } else {
            Record::Unlocked { line, uid, pos }
        });
    }

    /// The server's tick: items thrown off the ends.
    pub fn server_tick(&mut self, journal: &mut Journal) {
        self.tick_with(&mut EjectAtEnd, journal);
    }

    /// One tick of every line, asking `world` at the ends.
    pub fn tick_with(&mut self, world: &mut dyn Surroundings, journal: &mut Journal) {
        for index in 0..self.slots.len() {
            let id = LineId {
                index: index as u32,
                generation: self.generations[index],
            };
            let Some(l) = self.slots[index].as_mut() else {
                continue;
            };
            let speed = l.speed;
            if speed == 0.0 || l.items.is_empty() {
                continue;
            }
            let forward = speed > 0.0;
            let end = if forward {
                f32::from(l.shape.length)
            } else {
                0.0
            };
            let order: Vec<usize> = if forward {
                (0..l.items.len()).rev().collect()
            } else {
                (0..l.items.len()).collect()
            };
            let mut limit = end;
            let mut gone = Vec::new();
            for k in order {
                let it = &mut l.items[k];
                if !it.locked {
                    // Stops behind the item ahead, never pushed back by it.
                    it.pos = if forward {
                        (it.pos + speed).min(limit).max(it.pos)
                    } else {
                        (it.pos + speed).max(limit).min(it.pos)
                    };
                }
                let at_end = it.pos == end;
                if at_end
                    && world.ending(id) == Ending::Eject
                    && (limit == end)
                    && !it.locked
                {
                    gone.push(it.uid);
                    continue;
                }
                limit = if forward { it.pos - 1.0 } else { it.pos + 1.0 };
            }
            l.items.retain(|i| !gone.contains(&i.uid));
            for uid in gone {
                journal.push(Record::Removed {
                    line: id,
                    uid,
                    reason: RemoveReason::Ejected,
                });
            }
        }
    }

    /// The items of `line`.
    pub fn list(&self, line: LineId) -> Vec<ItemView> {
        self.line(line).map(|l| l.items.clone()).unwrap_or_default()
    }

    /// The live lines.
    pub fn lines(&self) -> Vec<LineId> {
        (0..self.slots.len())
            .filter(|&i| self.slots[i].is_some())
            .map(|i| LineId {
                index: i as u32,
                generation: self.generations[i],
            })
            .collect()
    }
}

impl View for TestLines {
    fn line_at(&self, controller: Pos) -> Option<LineId> {
        self.lines()
            .into_iter()
            .find(|&l| self.line(l).is_some_and(|l| l.shape.controller == controller))
    }
    fn shape(&self, line: LineId) -> Option<LineShape> {
        self.line(line).map(|l| l.shape)
    }
    fn speed(&self, line: LineId) -> f32 {
        self.line(line).map_or(0.0, |l| l.speed)
    }
    fn items(&self, line: LineId, out: &mut Vec<ItemView>) {
        out.clear();
        if let Some(l) = self.line(line) {
            out.extend_from_slice(&l.items);
        }
    }
    fn key(&self, item: ItemId) -> &str {
        self.keys.key(item)
    }
}

impl Store for TestLines {
    fn create(&mut self, shape: LineShape, speed: f32) -> LineId {
        let mut j = Journal::default();
        let line = TestLines::create(self, shape, &mut j);
        self.set_speed(line, speed, &mut j);
        line
    }
    fn remove(&mut self, line: LineId) {
        TestLines::remove(self, line, &mut Journal::default());
    }
    fn set_speed(&mut self, line: LineId, speed: f32) {
        TestLines::set_speed(self, line, speed, &mut Journal::default());
    }
    fn place(&mut self, line: LineId, item: &ItemView) -> Uid {
        self.put(line, *item)
    }
    fn take(&mut self, line: LineId, uid: Uid) {
        if let Some(l) = self.line_mut(line) {
            l.items.retain(|i| i.uid != uid);
        }
    }
    fn set_count(&mut self, line: LineId, uid: Uid, count: u8) -> Uid {
        if let Some(i) = self
            .line_mut(line)
            .and_then(|l| l.items.iter_mut().find(|i| i.uid == uid))
        {
            i.count = count;
        }
        uid
    }
    fn set_lock(&mut self, line: LineId, uid: Uid, locked: bool, pos: f32) -> Uid {
        let Some(l) = self.line_mut(line) else {
            return uid;
        };
        if let Some(i) = l.items.iter_mut().find(|i| i.uid == uid) {
            i.locked = locked;
            i.pos = pos;
        }
        l.items.sort_by(|a, b| a.pos.total_cmp(&b.pos));
        uid
    }
    fn items(&self, line: LineId, out: &mut Vec<ItemView>) {
        View::items(self, line, out);
    }
    fn tick(&mut self, world: &mut dyn Surroundings) {
        self.tick_with(world, &mut Journal::default());
    }
}

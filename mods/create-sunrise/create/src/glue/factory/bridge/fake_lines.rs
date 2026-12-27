//! A stand-in for `factory::Lines` in the bridge's tests that records what it was asked (woken
//! lines, holds): the same operations on plain vectors, journaled as the real one journals
//! them. Its tick only lands queued inserts; it moves nothing.

use super::store::LineStore;
use factory::{
    ItemId, ItemView, Journal, LineId, LineShape, NewItem, Record, RemoveReason, Surroundings, Uid,
};

struct FakeLine {
    shape: LineShape,
    speed: f32,
    items: Vec<ItemView>,
    queued: Vec<(Uid, NewItem)>,
    awake: bool,
}

#[derive(Default)]
pub(crate) struct FakeLines {
    lines: Vec<Option<FakeLine>>,
    next_uid: u32,
    /// Lines woken since the test last looked (`take_woken`).
    pub woken: Vec<LineId>,
    /// Items held still by `hold_externally`.
    pub held: Vec<Uid>,
}

fn view(uid: Uid, n: &NewItem) -> ItemView {
    ItemView {
        uid,
        item: n.item,
        count: n.count,
        pos: n.pos,
        side: n.side,
        locked: false,
    }
}

fn inserted(line: LineId, uid: Uid, n: &NewItem) -> Record {
    Record::Inserted {
        line,
        uid,
        item: n.item,
        count: n.count,
        pos: n.pos,
        tag: n.tag,
    }
}

fn id(index: usize) -> LineId {
    LineId {
        index: index as u32,
        generation: 0,
    }
}

impl FakeLines {
    fn line(&self, line: LineId) -> &FakeLine {
        self.lines[line.index as usize].as_ref().expect("live line")
    }

    fn line_mut(&mut self, line: LineId) -> &mut FakeLine {
        self.lines[line.index as usize].as_mut().expect("live line")
    }

    fn fresh(&mut self) -> Uid {
        self.next_uid += 1;
        Uid(self.next_uid - 1)
    }

    pub fn shape(&self, line: LineId) -> LineShape {
        self.line(line).shape
    }

    pub fn speed(&self, line: LineId) -> f32 {
        self.line(line).speed
    }

    pub fn awake(&self, line: LineId) -> bool {
        self.line(line).awake
    }

    /// Puts the line to sleep, as the real one does when nothing on it moves.
    pub fn sleep(&mut self, line: LineId) {
        self.line_mut(line).awake = false;
    }
}

impl LineStore for FakeLines {
    fn create(&mut self, shape: LineShape) -> LineId {
        self.lines.push(Some(FakeLine {
            shape,
            speed: 0.0,
            items: Vec::new(),
            queued: Vec::new(),
            awake: true,
        }));
        id(self.lines.len() - 1)
    }

    fn reshape(&mut self, line: LineId, shape: LineShape, journal: &mut Journal) {
        self.line_mut(line).shape = shape;
        journal.push(Record::Reshaped { line });
    }

    fn remove(&mut self, line: LineId, journal: &mut Journal) -> Vec<ItemView> {
        let l = self.lines[line.index as usize].take().expect("live line");
        for i in &l.items {
            journal.push(Record::Removed {
                line,
                uid: i.uid,
                reason: RemoveReason::Broken,
            });
        }
        journal.push(Record::Reshaped { line });
        let queued = l.queued.into_iter().map(|(uid, n)| view(uid, &n));
        l.items.into_iter().chain(queued).collect()
    }

    fn set_speed(&mut self, line: LineId, speed: f32, journal: &mut Journal) {
        let l = self.line_mut(line);
        l.speed = speed;
        l.awake = true;
        journal.push(Record::Speed { line, speed });
    }

    fn queue_insert(&mut self, line: LineId, item: NewItem, _journal: &mut Journal) -> Uid {
        let uid = self.fresh();
        let l = self.line_mut(line);
        l.queued.push((uid, item));
        l.awake = true;
        uid
    }

    fn place(&mut self, line: LineId, item: NewItem, journal: &mut Journal) -> Uid {
        let uid = self.fresh();
        let l = self.line_mut(line);
        l.items.push(view(uid, &item));
        l.awake = true;
        journal.push(inserted(line, uid, &item));
        uid
    }

    fn set_locked(&mut self, line: LineId, uid: Uid, locked: bool, journal: &mut Journal) {
        let l = self.line_mut(line);
        let Some(i) = l.items.iter_mut().find(|i| i.uid == uid) else {
            return;
        };
        if i.locked == locked {
            return;
        }
        i.locked = locked;
        let pos = i.pos;
        journal.push(if locked {
            Record::Locked { line, uid, pos }
        } else {
            Record::Unlocked { line, uid, pos }
        });
    }

    fn extract(
        &mut self,
        line: LineId,
        uid: Uid,
        amount: u8,
        journal: &mut Journal,
    ) -> Option<(ItemId, u8)> {
        let l = self.line_mut(line);
        let at = l.items.iter().position(|i| i.uid == uid)?;
        let i = &mut l.items[at];
        let taken = amount.min(i.count);
        if taken == 0 {
            return None;
        }
        let item = i.item;
        i.count -= taken;
        l.awake = true;
        if i.count == 0 {
            l.items.remove(at);
            journal.push(Record::Removed {
                line,
                uid,
                reason: RemoveReason::Extracted,
            });
        } else {
            journal.push(Record::CountChanged {
                line,
                uid,
                count: l.items[at].count,
            });
        }
        Some((item, taken))
    }

    fn hold_externally(&mut self, _line: LineId, uid: Uid, held: bool) {
        self.held.retain(|u| *u != uid);
        if held {
            self.held.push(uid);
        }
    }

    fn for_each(&self, line: LineId, f: &mut dyn FnMut(ItemView)) {
        for i in &self.line(line).items {
            f(*i);
        }
    }

    fn is_awake(&self, line: LineId) -> bool {
        self.awake(line)
    }

    fn rouse(&mut self, line: LineId) {
        if let Some(l) = &mut self.lines[line.index as usize] {
            l.awake = true;
        }
    }

    fn wake(&mut self, line: LineId) {
        self.line_mut(line).awake = true;
        self.woken.push(line);
    }

    fn tick(&mut self, _world: &mut dyn Surroundings, journal: &mut Journal) {
        for (index, l) in self.lines.iter_mut().enumerate() {
            let Some(l) = l else { continue };
            for (uid, n) in std::mem::take(&mut l.queued) {
                journal.push(inserted(id(index), uid, &n));
                l.items.push(view(uid, &n));
            }
        }
    }
}

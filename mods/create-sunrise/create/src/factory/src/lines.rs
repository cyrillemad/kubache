//! Belt lines: the items of every live belt in dense arrays (design 4.3).
//!
//! Layout (front F1): per-line fields indexed by `LineId::index`; the items of all lines in one
//! pool of parallel arrays, each line owning a range of it, sorted by `pos` from the start of the
//! line, so reversing a belt moves nothing. A line that outgrows its range moves to the end of the
//! pool; the pool is compacted when its holes outweigh the live ranges.
//!
//! Only lines awake are ticked. A line falls asleep when nothing on it can move or change until
//! something around it does (`wake`, an insert, an extract, a new speed or shape). A line whose
//! items wait on a receiver of the old path that can't say it has room again dozes: it is looked
//! at again every `DOZE_TICKS`.

use rustc_hash::FxHashMap;

use crate::ids::{Dir, ItemId, LineId, Pos, Slope, Uid};
use crate::journal::{Journal, Record, RemoveReason};
use crate::surroundings::{Ending, Points, Surroundings};

#[cfg(test)]
mod bench;
#[cfg(test)]
pub(crate) mod fake;
#[cfg(any(test, feature = "math"))]
mod motion;
#[cfg(test)]
mod props;
#[cfg(test)]
mod tests;
mod tick;

pub(crate) const INSERT_MARGIN: f32 = 0.25;

/// Same rounding for a live step and for replaying the client's lateral easing.
pub(crate) fn eased_side(uid: Uid, side: f32, distance: f32) -> f32 {
    let target = (uid.belt_angle() - 180) as f32 / 1080.0;
    let across = target - side;
    side + (across * distance.abs() * 6.0).clamp(-across.abs(), across.abs())
}

/// How many ticks a dozing line waits before it looks at its end and funnels again (design 4.3,
/// starting N = 8).
pub const DOZE_TICKS: u32 = 8;

/// A moving line writes `Moved` at most once per this many ticks, and once more when it stops
/// (design 4.5: saved positions lag at most 40 ticks).
pub const MOVED_EVERY: u32 = 40;

// Alarms are removed on the first visit to their slot. Cover the longest
// interval and keep wrapping u32 ticks aligned to the same wheel.
const WHEEL: u32 = if cfg!(any(test, feature = "math")) {
    MOVED_EVERY.next_power_of_two()
} else {
    DOZE_TICKS
};

/// The shape of one belt: a chain of segments from its controller, up to 20 long.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LineShape {
    pub controller: Pos,
    pub length: u8,
    pub facing: Dir,
    pub slope: Slope,
}

/// An item to put on a line.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NewItem {
    pub item: ItemId,
    pub count: u8,
    /// Along the line, in blocks from the start.
    pub pos: f32,
    /// Across the line.
    pub side: f32,
    /// The way it came in from, if it came from the side.
    pub from: Option<Dir>,
    /// The caller's opaque tag (0: none): never read by the core, copied into
    /// `Record::Inserted` when the item lands, so the caller can find its side data again
    /// (a machine's outputs included).
    pub tag: u32,
}

/// Where an unconsumed input waits to cross a machine again. A save
/// between conversion and landing must keep the very same position.
pub fn held_position(segment: i32, positive: bool) -> f32 {
    segment as f32 + 0.5 - if positive { 1.0 / 512.0 } else { -1.0 / 512.0 }
}

/// An item on a line, as readers see it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ItemView {
    pub uid: Uid,
    pub item: ItemId,
    pub count: u8,
    pub pos: f32,
    pub side: f32,
    pub locked: bool,
}

/// Item flags in the pool.
pub(crate) const LOCKED: u8 = 1;
/// Left the line this tick; dropped from the range when the line's tick ends.
pub(crate) const DEAD: u8 = 2;
/// Held still from outside (`lockedExternally`: a mechanical arm reaching for it) until let go.
pub(crate) const HELD: u8 = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum State {
    /// The slot holds no line.
    Free,
    Awake,
    #[cfg(any(test, feature = "math"))]
    Projected,
    Asleep,
    /// Asleep until `alarm`.
    Dozing,
}

/// All lines of a dimension.
pub struct Lines {
    // Per line.
    pub(crate) shape: Vec<LineShape>,
    /// Blocks per tick, signed.
    pub(crate) speed: Vec<f32>,
    generation: Vec<u32>,
    /// Range of the line's items in the pool, and its capacity there.
    pub(crate) items_start: Vec<u32>,
    pub(crate) items_len: Vec<u32>,
    items_cap: Vec<u32>,
    pub(crate) state: Vec<State>,
    /// The tick a dozing line wakes at.
    alarm: Vec<u32>,
    #[cfg(any(test, feature = "math"))]
    projected_at: Vec<u32>,
    #[cfg(any(test, feature = "math"))]
    motion_views: Vec<std::sync::OnceLock<Vec<[f32; 2]>>>,
    #[cfg(any(test, feature = "math"))]
    projected_steps: [u64; 2],
    /// Inserts that land on the line on the next tick (`toInsert`).
    pub(crate) queued: Vec<Vec<(Uid, NewItem)>>,
    /// What the end does, kept until `wake`.
    pub(crate) ending: Vec<Option<Ending>>,
    /// The points of interest, kept until `wake`.
    pub(crate) points: Vec<Option<Points>>,
    /// The tick `Moved` was last written, `u32::MAX` for never.
    pub(crate) moved_at: Vec<u32>,
    /// Moved since the last `Moved`.
    pub(crate) moved_pending: Vec<bool>,
    /// Freed line indices.
    free_lines: Vec<u32>,
    /// Lines to tick, unordered and possibly with repeats until the tick sorts them.
    awake: Vec<u32>,
    /// Dozing lines by `alarm % WHEEL`.
    alarms: Vec<Vec<u32>>,

    // Item pool.
    pub(crate) uid: Vec<Uid>,
    pub(crate) item: Vec<ItemId>,
    pub(crate) count: Vec<u8>,
    pub(crate) pos: Vec<f32>,
    pub(crate) side: Vec<f32>,
    /// `LOCKED`, `DEAD`.
    pub(crate) flags: Vec<u8>,
    /// Pool slots in no line's range.
    holes: u32,

    // Side tables by uid.
    pub(crate) inserted_from: FxHashMap<Uid, Dir>,

    /// Controller position to line, for outside queries only.
    at: FxHashMap<Pos, LineId>,
    next_uid: u32,
    /// Ticks so far.
    pub(crate) now: u32,
}

impl Default for Lines {
    fn default() -> Self {
        Self::new()
    }
}

impl Lines {
    pub fn new() -> Self {
        Lines {
            shape: Vec::new(),
            speed: Vec::new(),
            generation: Vec::new(),
            items_start: Vec::new(),
            items_len: Vec::new(),
            items_cap: Vec::new(),
            state: Vec::new(),
            alarm: Vec::new(),
            #[cfg(any(test, feature = "math"))]
            projected_at: Vec::new(),
            #[cfg(any(test, feature = "math"))]
            motion_views: Vec::new(),
            #[cfg(any(test, feature = "math"))]
            projected_steps: [0; 2],
            queued: Vec::new(),
            ending: Vec::new(),
            points: Vec::new(),
            moved_at: Vec::new(),
            moved_pending: Vec::new(),
            free_lines: Vec::new(),
            awake: Vec::new(),
            alarms: vec![Vec::new(); WHEEL as usize],
            uid: Vec::new(),
            item: Vec::new(),
            count: Vec::new(),
            pos: Vec::new(),
            side: Vec::new(),
            flags: Vec::new(),
            holes: 0,
            inserted_from: FxHashMap::default(),
            at: FxHashMap::default(),
            next_uid: 0,
            now: 0,
        }
    }

    /// The slot of `line` if it is live.
    fn index(&self, line: LineId) -> Option<usize> {
        let i = line.index as usize;
        (i < self.generation.len()
            && self.generation[i] == line.generation
            && self.state[i] != State::Free)
            .then_some(i)
    }

    fn live_index(&self, line: LineId, what: &str) -> usize {
        self.index(line)
            .unwrap_or_else(|| panic!("Lines::{what}: {line:?} is not a live line"))
    }

    pub(crate) fn id(&self, i: usize) -> LineId {
        LineId {
            index: i as u32,
            generation: self.generation[i],
        }
    }

    /// Every live line.
    pub fn live(&self) -> impl Iterator<Item = LineId> + '_ {
        (0..self.state.len())
            .filter(|&i| self.state[i] != State::Free)
            .map(|i| self.id(i))
    }

    /// Logically active, including time advanced by a projection. Gates must still see it.
    pub fn is_awake(&self, line: LineId) -> bool {
        self.index(line)
            .is_some_and(|i| !matches!(self.state[i], State::Asleep | State::Dozing))
    }

    /// The side it came in from of item `uid`, if it came from the side and is still on a line.
    pub fn inserted_from(&self, uid: Uid) -> Option<Dir> {
        self.inserted_from.get(&uid).copied()
    }

    /// A new empty line. It sleeps until something is queued on it.
    pub fn create(&mut self, shape: LineShape) -> LineId {
        let i = match self.free_lines.pop() {
            Some(i) => {
                let i = i as usize;
                self.shape[i] = shape;
                self.speed[i] = 0.0;
                self.state[i] = State::Asleep;
                self.ending[i] = None;
                self.points[i] = None;
                self.moved_at[i] = u32::MAX;
                self.moved_pending[i] = false;
                i
            }
            None => {
                self.shape.push(shape);
                self.speed.push(0.0);
                self.generation.push(0);
                self.items_start.push(0);
                self.items_len.push(0);
                self.items_cap.push(0);
                self.state.push(State::Asleep);
                self.alarm.push(u32::MAX);
                #[cfg(any(test, feature = "math"))]
                self.projected_at.push(0);
                #[cfg(any(test, feature = "math"))]
                self.motion_views.push(std::sync::OnceLock::new());
                self.queued.push(Vec::new());
                self.ending.push(None);
                self.points.push(None);
                self.moved_at.push(u32::MAX);
                self.moved_pending.push(false);
                self.shape.len() - 1
            }
        };
        let id = self.id(i);
        self.at.insert(shape.controller, id);
        id
    }

    /// Changes the shape of `line`, keeping its items (`Reshaped`). Items past a shorter line's
    /// end are put at its end.
    pub fn reshape(&mut self, line: LineId, shape: LineShape, journal: &mut Journal) {
        let i = self.live_index(line, "reshape");
        self.resume_motion(i);
        let old = self.shape[i].controller;
        if self.at.get(&old) == Some(&line) {
            self.at.remove(&old);
        }
        self.at.insert(shape.controller, line);
        self.shape[i] = shape;
        let end = f32::from(shape.length);
        let s = self.items_start[i] as usize;
        for p in &mut self.pos[s..s + self.items_len[i] as usize] {
            *p = p.clamp(0.0, end);
        }
        journal.push(Record::Reshaped { line });
        self.wake(line);
    }

    /// Removes `line` and gives back the items it held, queued inserts included. The ones on the
    /// line are journaled `Removed { Broken }`; queued ones never were on it. Then `Reshaped`,
    /// even for an empty line, so clients learn the line is gone.
    pub fn remove(&mut self, line: LineId, journal: &mut Journal) -> Vec<ItemView> {
        let Some(i) = self.index(line) else {
            return Vec::new();
        };
        let s = self.items_start[i] as usize;
        let n = self.items_len[i] as usize;
        self.resume_motion(i);
        let mut out = Vec::with_capacity(n + self.queued[i].len());
        for j in s..s + n {
            out.push(self.view(j));
            self.inserted_from.remove(&self.uid[j]);
            journal.push(Record::Removed {
                line,
                uid: self.uid[j],
                reason: RemoveReason::Broken,
            });
        }
        for (uid, ni) in self.queued[i].drain(..) {
            out.push(ItemView {
                uid,
                item: ni.item,
                count: ni.count,
                pos: ni.pos,
                side: ni.side,
                locked: false,
            });
        }
        journal.push(Record::Reshaped { line });
        let controller = self.shape[i].controller;
        if self.at.get(&controller) == Some(&line) {
            self.at.remove(&controller);
        }
        self.holes += self.items_cap[i];
        self.items_start[i] = 0;
        self.items_len[i] = 0;
        self.items_cap[i] = 0;
        self.state[i] = State::Free;
        self.alarm[i] = u32::MAX;
        self.generation[i] = self.generation[i].wrapping_add(1);
        self.free_lines.push(i as u32);
        out
    }

    /// The line whose controller is at `controller`.
    pub fn line_at(&self, controller: Pos) -> Option<LineId> {
        self.at.get(&controller).copied()
    }

    /// Only facts already obtained by the live tick. Never probes the world.
    #[cfg(feature = "math")]
    pub fn observed_points(&self, line: LineId) -> Option<(Points, Option<Ending>)> {
        let i = self.index(line)?;
        Some((self.points[i]?, self.ending[i]))
    }

    /// The shape of `line`. Panics for a line that is gone.
    pub fn shape(&self, line: LineId) -> LineShape {
        self.shape[self.live_index(line, "shape")]
    }

    /// The speed of `line`, blocks per tick, signed. Panics for a line that is gone.
    pub fn speed(&self, line: LineId) -> f32 {
        self.speed[self.live_index(line, "speed")]
    }

    /// Sets the speed of `line` (blocks per tick, signed) and wakes it (`Speed`).
    pub fn set_speed(&mut self, line: LineId, speed: f32, journal: &mut Journal) {
        let i = self.live_index(line, "set_speed");
        if self.speed[i] == speed {
            return;
        }
        self.resume_motion(i);
        self.speed[i] = speed;
        journal.push(Record::Speed { line, speed });
        self.wake_index(i);
    }

    /// Queues `item` for `line`: it lands at the start of the line's next tick whatever its speed
    /// (0 included), and the line wakes for it. Panics for a line that is gone.
    pub fn queue_insert(&mut self, line: LineId, item: NewItem) -> Uid {
        let i = self.live_index(line, "queue_insert");
        let uid = self.fresh_uid();
        self.queued[i].push((uid, item));
        self.wake_index(i);
        uid
    }

    /// The client only mirrors server stacks. Keep the supplied uid so even a late
    /// subscriber predicts the same lateral motion without another wire field.
    pub(crate) fn place_replica(&mut self, line: LineId, uid: Uid, item: NewItem) {
        let i = self.live_index(line, "place_replica");
        self.resume_motion(i);
        self.land(i, uid, &item);
        self.wake_index(i);
    }

    /// Puts `item` on `line` at once (`Inserted`), not on the next tick: a belt that becomes live
    /// (formed, loaded, a transaction rolled back) has its items there for anything that reads or
    /// takes them before the next tick. Wakes the line. Panics for a line that is gone.
    pub fn place(&mut self, line: LineId, item: NewItem, journal: &mut Journal) -> Uid {
        let i = self.live_index(line, "place");
        let uid = self.fresh_uid();
        self.resume_motion(i);
        self.land(i, uid, &item);
        journal.push(Record::Inserted {
            line,
            uid,
            item: item.item,
            count: item.count,
            pos: item.pos,
            tag: item.tag,
        });
        self.wake_index(i);
        uid
    }

    /// Holds item `uid` still (`held`) or lets it go (`lockedExternally`): a held item doesn't
    /// move, and the ones behind it stop behind it, until it is let go. Letting go wakes the line.
    /// Nothing for an item not on the line.
    pub fn hold_externally(&mut self, line: LineId, uid: Uid, held: bool) {
        let Some((i, j)) = self.find(line, uid) else {
            return;
        };
        self.resume_motion(i);
        if held {
            self.flags[j] |= HELD;
        } else if self.flags[j] & HELD != 0 {
            self.flags[j] &= !HELD;
            self.wake_index(i);
        }
    }

    /// Locks item `uid` (a machine holds it where it is) or unlocks it, journaled `Locked` /
    /// `Unlocked`; nothing when it already is so, or is not on the line. Wakes the line: its tick
    /// asks the machine about a locked item and lets it go when none acts.
    pub fn set_locked(&mut self, line: LineId, uid: Uid, locked: bool, journal: &mut Journal) {
        let Some((i, j)) = self.find(line, uid) else {
            return;
        };
        if (self.flags[j] & LOCKED != 0) == locked {
            return;
        }
        self.resume_motion(i);
        let pos = self.pos[j];
        if locked {
            self.flags[j] |= LOCKED;
            journal.push(Record::Locked { line, uid, pos });
        } else {
            self.flags[j] &= !LOCKED;
            journal.push(Record::Unlocked { line, uid, pos });
        }
        self.wake_index(i);
    }

    /// The line slot and pool slot of item `uid` on `line`.
    fn find(&self, line: LineId, uid: Uid) -> Option<(usize, usize)> {
        let i = self.index(line)?;
        let s = self.items_start[i] as usize;
        let j = (s..s + self.items_len[i] as usize).find(|&j| self.uid[j] == uid)?;
        Some((i, j))
    }

    pub(crate) fn fresh_uid(&mut self) -> Uid {
        let uid = Uid(self.next_uid);
        self.next_uid = self.next_uid.wrapping_add(1);
        uid
    }

    /// Takes up to `amount` of item `uid` off `line`: what was taken. None for zero, for an item
    /// not (yet) on the line, or a line that is gone.
    pub fn extract(
        &mut self,
        line: LineId,
        uid: Uid,
        amount: u8,
        journal: &mut Journal,
    ) -> Option<(ItemId, u8)> {
        if amount == 0 {
            return None;
        }
        let (i, j) = self.find(line, uid)?;
        self.resume_motion(i);
        let item = self.item[j];
        let taken = amount.min(self.count[j]);
        self.count[j] -= taken;
        if self.count[j] == 0 {
            journal.push(Record::Removed {
                line,
                uid,
                reason: RemoveReason::Extracted,
            });
            self.inserted_from.remove(&uid);
            self.remove_at(i, j);
        } else {
            journal.push(Record::CountChanged {
                line,
                uid,
                count: self.count[j],
            });
        }
        self.wake_index(i);
        Some((item, taken))
    }

    /// The items on `line`, from the start of the line. Nothing for a line that is gone.
    pub fn items(&self, line: LineId) -> impl Iterator<Item = ItemView> + '_ {
        let range = match self.index(line) {
            Some(i) => {
                let s = self.items_start[i] as usize;
                s..s + self.items_len[i] as usize
            }
            None => 0..0,
        };
        #[cfg(any(test, feature = "math"))]
        let motion = self.index(line).and_then(|i| self.motion_view(i));
        range.map(move |j| {
            let item = self.view(j);
            #[cfg(any(test, feature = "math"))]
            if let Some((start, positions)) = motion {
                let [pos, side] = positions[j - start];
                return ItemView { pos, side, ..item };
            }
            item
        })
    }

    /// Wakes `line`: something around it changed. It looks at its end and its points of
    /// interest again.
    pub fn wake(&mut self, line: LineId) {
        if let Some(i) = self.index(line) {
            self.ending[i] = None;
            self.points[i] = None;
            self.wake_index(i);
        }
    }

    /// Wakes `line` for one more look at its end and funnels: what it waited for has room now.
    /// Nothing around it changed, so what it knows of its surroundings stays.
    pub fn rouse(&mut self, line: LineId) {
        if let Some(i) = self.index(line) {
            self.wake_index(i);
        }
    }

    #[inline]
    fn resume_motion(&mut self, _i: usize) {
        #[cfg(any(test, feature = "math"))]
        if self.state[_i] == State::Projected {
            self.finish_motion(_i, self.now);
        }
    }

    pub(crate) fn wake_index(&mut self, i: usize) {
        self.resume_motion(i);
        if matches!(self.state[i], State::Asleep | State::Dozing) {
            self.state[i] = State::Awake;
            self.alarm[i] = u32::MAX;
            self.awake.push(i as u32);
        }
    }

    /// One tick of every line awake.
    pub fn tick(&mut self, world: &mut dyn Surroundings, journal: &mut Journal) {
        self.now = self.now.wrapping_add(1);
        let now = self.now;
        let slot = (now % WHEEL) as usize;
        let mut due = std::mem::take(&mut self.alarms[slot]);
        for &i in &due {
            let i = i as usize;
            // The alarm is the first ordinary tick, never part of the interval.
            #[cfg(any(test, feature = "math"))]
            if self.state[i] == State::Projected && self.alarm[i] == now {
                self.finish_motion(i, now.wrapping_sub(1));
            }
            if self.state[i] == State::Dozing && self.alarm[i] == now {
                self.wake_index(i);
            }
        }
        due.clear();
        if self.alarms[slot].is_empty() {
            self.alarms[slot] = due;
        }

        let mut awake = std::mem::take(&mut self.awake);
        awake.sort_unstable();
        awake.dedup();
        for &i in &awake {
            let i = i as usize;
            if self.state[i] != State::Awake {
                continue;
            }
            match self.tick_line(i, world, journal) {
                tick::After::Awake => self.awake.push(i as u32),
                tick::After::Asleep => self.state[i] = State::Asleep,
                tick::After::Dozing => {
                    self.state[i] = State::Dozing;
                    let at = now.wrapping_add(DOZE_TICKS);
                    self.alarm[i] = at;
                    self.alarms[(at % WHEEL) as usize].push(i as u32);
                }
            }
        }
        awake.clear();
        if self.awake.is_empty() {
            self.awake = awake;
        }
        if self.holes as usize > self.uid.len() / 2 + 1024 {
            self.compact();
        }
    }

    pub(crate) fn view(&self, j: usize) -> ItemView {
        ItemView {
            uid: self.uid[j],
            item: self.item[j],
            count: self.count[j],
            pos: self.pos[j],
            side: self.side[j],
            locked: self.flags[j] & LOCKED != 0,
        }
    }

    /// Room for `extra` more items in line `i`'s range: moves it to the end of the pool if not.
    fn reserve(&mut self, i: usize, extra: usize) {
        let len = self.items_len[i] as usize;
        if len + extra <= self.items_cap[i] as usize {
            return;
        }
        let cap = (2 * (len + extra)).max(8);
        let old = self.items_start[i] as usize;
        let new = self.uid.len();
        let grow = new + cap;
        self.uid.resize(grow, Uid(0));
        self.item.resize(grow, ItemId(0));
        self.count.resize(grow, 0);
        self.pos.resize(grow, 0.0);
        self.side.resize(grow, 0.0);
        self.flags.resize(grow, 0);
        self.uid.copy_within(old..old + len, new);
        self.item.copy_within(old..old + len, new);
        self.count.copy_within(old..old + len, new);
        self.pos.copy_within(old..old + len, new);
        self.side.copy_within(old..old + len, new);
        self.flags.copy_within(old..old + len, new);
        self.holes += self.items_cap[i];
        self.items_start[i] = new as u32;
        self.items_cap[i] = cap as u32;
    }

    /// Puts an item on line `i` in order of `pos` (after any at the same place).
    pub(crate) fn land(&mut self, i: usize, uid: Uid, ni: &NewItem) {
        self.reserve(i, 1);
        let s = self.items_start[i] as usize;
        let n = self.items_len[i] as usize;
        let end = s + n;
        let at = s + self.pos[s..end].partition_point(|&p| p <= ni.pos);
        self.uid.copy_within(at..end, at + 1);
        self.item.copy_within(at..end, at + 1);
        self.count.copy_within(at..end, at + 1);
        self.pos.copy_within(at..end, at + 1);
        self.side.copy_within(at..end, at + 1);
        self.flags.copy_within(at..end, at + 1);
        self.uid[at] = uid;
        self.item[at] = ni.item;
        self.count[at] = ni.count;
        self.pos[at] = ni.pos;
        self.side[at] = ni.side;
        self.flags[at] = 0;
        self.items_len[i] += 1;
        if let Some(d) = ni.from {
            self.inserted_from.insert(uid, d);
        }
    }

    /// Takes the item at pool slot `j` out of line `i`'s range, shifting the rest down.
    fn remove_at(&mut self, i: usize, j: usize) {
        let end = (self.items_start[i] + self.items_len[i]) as usize;
        self.uid.copy_within(j + 1..end, j);
        self.item.copy_within(j + 1..end, j);
        self.count.copy_within(j + 1..end, j);
        self.pos.copy_within(j + 1..end, j);
        self.side.copy_within(j + 1..end, j);
        self.flags.copy_within(j + 1..end, j);
        self.items_len[i] -= 1;
    }

    /// Drops the items marked `DEAD` from line `i`'s range, keeping the order.
    pub(crate) fn sweep_dead(&mut self, i: usize) {
        let s = self.items_start[i] as usize;
        let end = s + self.items_len[i] as usize;
        let mut w = s;
        for r in s..end {
            if self.flags[r] & DEAD != 0 {
                continue;
            }
            if w != r {
                self.uid[w] = self.uid[r];
                self.item[w] = self.item[r];
                self.count[w] = self.count[r];
                self.pos[w] = self.pos[r];
                self.side[w] = self.side[r];
                self.flags[w] = self.flags[r];
            }
            w += 1;
        }
        self.items_len[i] = (w - s) as u32;
    }

    /// Restores the order by `pos` in line `i`'s range after items were put back (a funnel's
    /// entry, a tunnel's stop): insertion sort, linear on a range that is nearly sorted.
    pub(crate) fn resort(&mut self, i: usize) {
        let s = self.items_start[i] as usize;
        let end = s + self.items_len[i] as usize;
        for k in s + 1..end {
            let mut m = k;
            while m > s && self.pos[m - 1] > self.pos[m] {
                self.uid.swap(m - 1, m);
                self.item.swap(m - 1, m);
                self.count.swap(m - 1, m);
                self.pos.swap(m - 1, m);
                self.side.swap(m - 1, m);
                self.flags.swap(m - 1, m);
                m -= 1;
            }
        }
    }

    /// Rebuilds the pool with the live ranges only, in line order.
    fn compact(&mut self) {
        let live: usize = self.items_cap.iter().map(|&c| c as usize).sum();
        let mut uid = Vec::with_capacity(live);
        let mut item = Vec::with_capacity(live);
        let mut count = Vec::with_capacity(live);
        let mut pos = Vec::with_capacity(live);
        let mut side = Vec::with_capacity(live);
        let mut flags = Vec::with_capacity(live);
        for i in 0..self.state.len() {
            let s = self.items_start[i] as usize;
            let n = self.items_len[i] as usize;
            let cap = self.items_cap[i] as usize;
            let start = uid.len();
            uid.extend_from_slice(&self.uid[s..s + n]);
            item.extend_from_slice(&self.item[s..s + n]);
            count.extend_from_slice(&self.count[s..s + n]);
            pos.extend_from_slice(&self.pos[s..s + n]);
            side.extend_from_slice(&self.side[s..s + n]);
            flags.extend_from_slice(&self.flags[s..s + n]);
            let grow = start + cap;
            uid.resize(grow, Uid(0));
            item.resize(grow, ItemId(0));
            count.resize(grow, 0);
            pos.resize(grow, 0.0);
            side.resize(grow, 0.0);
            flags.resize(grow, 0);
            self.items_start[i] = start as u32;
        }
        self.uid = uid;
        self.item = item;
        self.count = count;
        self.pos = pos;
        self.side = side;
        self.flags = flags;
        self.holes = 0;
    }
}

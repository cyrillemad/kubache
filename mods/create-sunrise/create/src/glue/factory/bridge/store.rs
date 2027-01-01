//! The new core's state for one dimension, as the bridge keeps it: the lines (`factory::Lines`),
//! the item keys, the journal, and what the engine's `belt::Item` has that a line does not.
//!
//! A line holds an item's key, count, position, sideways offset and `locked`. The rest of the
//! engine's item (angle, where and from which side it was put on, fan and assembly progress,
//! the transient flags) lives here, by `Uid`. Which way a belt's list runs (`positive`, the
//! engine's `BeltInventory.beltMovementPositive`) lives here too, per belt.
//!
//! Every method names a belt by its controller and answers as the engine's `Inventory` would
//! (`E/belt.rs`), so a port over this store can stand in for `Belt::items`.

use create_engine::belt::{Inventory, Item, Process};
use create_engine::kinetics::Dir as EDir;
use factory::{
    Dir, Interner, ItemId, ItemView, Journal, LineId, LineShape, Lines, NewItem, Pos, Record,
    Slope, Surroundings, Uid,
};
use std::collections::HashMap;

use super::gates::{self, Gates};
use super::side::{Adapter, OldWorld};
use std::cell::RefCell;
use std::rc::Rc;

/// A store's entrances, shared with who asks for them while the store is busy.
pub(crate) type SharedGates = Rc<RefCell<Gates>>;

/// What the bridge asks of a line store: the part of `factory::Lines` it uses, so its tests can
/// also run on a stand-in that records what it was asked. A stack leaves whole through
/// `extract` of `u8::MAX` ([`take_off`]).
pub(crate) trait LineStore {
    fn create(&mut self, shape: LineShape) -> LineId;
    fn reshape(&mut self, line: LineId, shape: LineShape, journal: &mut Journal);
    fn remove(&mut self, line: LineId, journal: &mut Journal) -> Vec<ItemView>;
    fn set_speed(&mut self, line: LineId, speed: f32, journal: &mut Journal);
    /// On the line from its next tick.
    fn queue_insert(&mut self, line: LineId, item: NewItem, journal: &mut Journal) -> Uid;
    /// On the line now, not locked; writes `Inserted`.
    fn place(&mut self, line: LineId, item: NewItem, journal: &mut Journal) -> Uid;
    /// A machine holds item `uid` where it is (`Locked`), or lets it go (`Unlocked`).
    fn set_locked(&mut self, line: LineId, uid: Uid, locked: bool, journal: &mut Journal);
    fn extract(
        &mut self,
        line: LineId,
        uid: Uid,
        amount: u8,
        journal: &mut Journal,
    ) -> Option<(ItemId, u8)>;
    /// `lockedExternally`: while `held`, item `uid` stands still.
    fn hold_externally(&mut self, line: LineId, uid: Uid, held: bool);
    /// The items on the line (queued inserts not among them).
    fn for_each(&self, line: LineId, f: &mut dyn FnMut(ItemView));
    fn wake(&mut self, line: LineId);
    fn is_awake(&self, line: LineId) -> bool;
    /// Wakes `line`, keeping what it knows of its surroundings.
    fn rouse(&mut self, line: LineId);
    fn tick(&mut self, world: &mut dyn Surroundings, journal: &mut Journal);
}

impl LineStore for Lines {
    fn create(&mut self, shape: LineShape) -> LineId {
        Lines::create(self, shape)
    }
    fn reshape(&mut self, line: LineId, shape: LineShape, journal: &mut Journal) {
        Lines::reshape(self, line, shape, journal)
    }
    fn remove(&mut self, line: LineId, journal: &mut Journal) -> Vec<ItemView> {
        Lines::remove(self, line, journal)
    }
    fn set_speed(&mut self, line: LineId, speed: f32, journal: &mut Journal) {
        Lines::set_speed(self, line, speed, journal)
    }
    fn queue_insert(&mut self, line: LineId, item: NewItem, _journal: &mut Journal) -> Uid {
        Lines::queue_insert(self, line, item)
    }
    fn place(&mut self, line: LineId, item: NewItem, journal: &mut Journal) -> Uid {
        Lines::place(self, line, item, journal)
    }
    fn set_locked(&mut self, line: LineId, uid: Uid, locked: bool, journal: &mut Journal) {
        Lines::set_locked(self, line, uid, locked, journal)
    }
    fn extract(
        &mut self,
        line: LineId,
        uid: Uid,
        amount: u8,
        journal: &mut Journal,
    ) -> Option<(ItemId, u8)> {
        Lines::extract(self, line, uid, amount, journal)
    }
    fn hold_externally(&mut self, line: LineId, uid: Uid, held: bool) {
        Lines::hold_externally(self, line, uid, held)
    }
    fn for_each(&self, line: LineId, f: &mut dyn FnMut(ItemView)) {
        for i in self.items(line) {
            f(i);
        }
    }
    fn wake(&mut self, line: LineId) {
        Lines::wake(self, line)
    }
    fn is_awake(&self, line: LineId) -> bool {
        Lines::is_awake(self, line)
    }
    fn rouse(&mut self, line: LineId) {
        Lines::rouse(self, line)
    }
    fn tick(&mut self, world: &mut dyn Surroundings, journal: &mut Journal) {
        Lines::tick(self, world, journal)
    }
}

/// Takes the whole stack `uid` off `line` (`Removed { Extracted }`): whether it was there.
pub(crate) fn take_off<L: LineStore>(
    lines: &mut L,
    line: LineId,
    uid: Uid,
    journal: &mut Journal,
) -> bool {
    lines.extract(line, uid, u8::MAX, journal).is_some()
}

/// The core's direction for the engine's.
pub(crate) fn dir_to_core(d: EDir) -> Dir {
    match d {
        EDir::Down => Dir::Down,
        EDir::Up => Dir::Up,
        EDir::North => Dir::North,
        EDir::South => Dir::South,
        EDir::West => Dir::West,
        EDir::East => Dir::East,
    }
}

/// The core's slope for the engine's.
pub(crate) fn slope_to_core(s: create_engine::belt::Slope) -> Slope {
    use create_engine::belt::Slope as S;
    match s {
        S::Horizontal => Slope::Horizontal,
        S::Upward => Slope::Upward,
        S::Downward => Slope::Downward,
        S::Vertical => Slope::Vertical,
        S::Sideways => Slope::Sideways,
    }
}

/// What the engine's item has beyond a line's view of it.
#[derive(Clone, Debug)]
pub(crate) struct Extra {
    pub item: ItemId,
    pub angle: i32,
    pub inserted_at: i32,
    pub inserted_from: Option<EDir>,
    pub fan: create_engine::fan::Progress,
    pub progress: Option<create_engine::sequenced::Progress>,
    pub held_externally: bool,
    pub at_funnel: bool,
    pub stalled: bool,
}

/// A live belt as the store knows it.
struct Belt {
    line: LineId,
    /// `beltMovementPositive`: the list runs from the far end of the positive direction.
    positive: bool,
    /// Items queued for the line's next tick, kept whole so a reader sees them as the engine's
    /// `to_insert`.
    queued: Vec<(Uid, Item)>,
    /// Its line has its real shape and speed (a belt attached inside an engine call gets them
    /// at the next phase).
    shaped: bool,
}

/// An item that may still be in the way where it was put on a belt.
#[derive(Clone, Copy)]
struct Fresh {
    uid: Uid,
    segment: i32,
    side: EDir,
    /// Where it was before the last tick; none until one saw it.
    was: Option<f32>,
}

pub(crate) struct Store<L: LineStore = Lines> {
    pub lines: L,
    pub interner: Interner,
    pub journal: Journal,
    belts: HashMap<Pos, Belt>,
    by_line: HashMap<LineId, Pos>,
    extra: HashMap<Uid, Extra>,
    /// Journal records already accounted for (keys released, side data dropped).
    settled: usize,
    /// What the old world made inside the lines' tick (a machine's outputs), by the tag its
    /// `NewItem` carries, until the core lands it (`Inserted { tag }`): kept whole, with its
    /// key's reference, so a reader or a save sees it as the engine's `to_insert` meanwhile.
    tagged: HashMap<u32, (LineId, ItemId, Item)>,
    /// The next tag to give (never 0, which is "none").
    next_tag: u32,
    /// Items held still by `hold_externally` for the next lines' tick, let go after it.
    held: Vec<(LineId, Uid)>,
    /// The items put on a segment from a side that may still be in the way there, by belt, in
    /// the order of their uids: what [`Store::gates`] is made of.
    fresh: HashMap<Pos, Vec<Fresh>>,
    pub gates: SharedGates,
}

/// The parts of the store the surroundings adapter works with while the lines tick.
pub(crate) struct Parts<'a> {
    belts: &'a HashMap<Pos, Belt>,
    pub interner: &'a mut Interner,
    pub extra: &'a mut HashMap<Uid, Extra>,
    pub by_line: &'a HashMap<LineId, Pos>,
    pub tagged: &'a mut HashMap<u32, (LineId, ItemId, Item)>,
    pub next_tag: &'a mut u32,
    pub gates: &'a RefCell<Gates>,
}

impl Parts<'_> {
    pub fn positive(&self, controller: Pos) -> bool {
        self.belts[&controller].positive
    }

    /// The engine's item for a line's view of one.
    pub fn item(&self, v: &ItemView) -> Item {
        make_item(self.interner, self.extra, v)
    }
}

/// The engine's item for a line's view of one, with its side data.
fn make_item(interner: &Interner, extra: &HashMap<Uid, Extra>, v: &ItemView) -> Item {
    let key = interner.key(v.item).to_owned();
    let mut i = Item::new(key, v.count, 0, false);
    i.position = v.pos;
    i.side_offset = v.side;
    i.locked = v.locked;
    if let Some(e) = extra.get(&v.uid) {
        i.angle = e.angle;
        i.inserted_at = e.inserted_at;
        i.inserted_from = e.inserted_from;
        i.fan = e.fan;
        i.progress = e.progress.clone();
        i.held_externally = e.held_externally;
        i.at_funnel = e.at_funnel;
        i.stalled = e.stalled;
    }
    i
}

/// The core's new item for engine item `item`, its key `id`.
pub(crate) fn new_item(id: ItemId, item: &Item, tag: u32) -> NewItem {
    NewItem {
        item: id,
        count: item.count,
        pos: item.position,
        side: item.side_offset,
        from: item.inserted_from.map(dir_to_core),
        tag,
    }
}

/// What engine item `item` has beyond a line's view of it.
pub(crate) fn extra_of(id: ItemId, item: &Item) -> Extra {
    Extra {
        item: id,
        angle: item.angle,
        inserted_at: item.inserted_at,
        inserted_from: item.inserted_from,
        fan: item.fan,
        progress: item.progress.clone(),
        held_externally: item.held_externally,
        at_funnel: item.at_funnel,
        stalled: item.stalled,
    }
}

impl<L: LineStore + Default> Default for Store<L> {
    fn default() -> Self {
        Store {
            lines: L::default(),
            interner: Interner::new(),
            journal: Journal::default(),
            belts: HashMap::new(),
            by_line: HashMap::new(),
            extra: HashMap::new(),
            settled: 0,
            tagged: HashMap::new(),
            next_tag: 1,
            held: Vec::new(),
            fresh: HashMap::new(),
            gates: SharedGates::default(),
        }
    }
}

impl<L: LineStore> Store<L> {
    /// The line of the live belt at `controller`.
    pub fn line_of(&self, controller: Pos) -> Option<LineId> {
        self.belts.get(&controller).map(|b| b.line)
    }

    /// The controller of `line`.
    pub fn controller_of(&self, line: LineId) -> Option<Pos> {
        self.by_line.get(&line).copied()
    }

    /// Pending input immediately after deferred transfers are flushed.
    #[cfg(feature = "math-shadow")]
    pub(crate) fn queued(&self, line: LineId) -> Option<&[(Uid, Item)]> {
        let controller = self.controller_of(line)?;
        Some(&self.belts.get(&controller)?.queued)
    }

    /// Every live belt, by controller.
    #[allow(dead_code)] // For the phase's passengers once `game.rs` is live.
    pub fn controllers(&self) -> impl Iterator<Item = Pos> + '_ {
        self.belts.keys().copied()
    }

    /// The belts whose line still needs its shape and speed.
    pub fn unshaped(&self) -> Vec<Pos> {
        self.belts
            .iter()
            .filter(|(_, b)| !b.shaped)
            .map(|(c, _)| *c)
            .collect()
    }

    /// Gives the line at `controller` its shape.
    pub fn set_shape(&mut self, controller: Pos, shape: LineShape) {
        let Some(b) = self.belts.get_mut(&controller) else {
            return;
        };
        b.shaped = true;
        self.lines.reshape(b.line, shape, &mut self.journal);
    }

    /// `positive` of the belt at `controller`.
    pub fn positive(&self, controller: Pos) -> Option<bool> {
        self.belts.get(&controller).map(|b| b.positive)
    }

    /// The belt at `controller` now runs at `speed` (direction aware, blocks a tick): its line
    /// takes the speed, and a nonzero speed against the list's direction turns the list round
    /// (`Inventory::update_direction`). Whether it turned.
    pub fn set_speed(&mut self, controller: Pos, speed: f32) -> bool {
        let Some(b) = self.belts.get_mut(&controller) else {
            return false;
        };
        self.lines.set_speed(b.line, speed, &mut self.journal);
        if speed == 0.0 || b.positive == (speed > 0.0) {
            return false;
        }
        b.positive = !b.positive;
        true
    }

    /// Wakes the line at `controller`.
    pub fn wake(&mut self, controller: Pos) {
        if let Some(b) = self.belts.get(&controller) {
            self.lines.wake(b.line);
        }
    }

    fn intern(&mut self, item: &Item) -> (NewItem, Extra) {
        let id = self.interner.intern(&item.item);
        (new_item(id, item, 0), extra_of(id, item))
    }

    /// The engine's item for a line's view of one.
    pub fn item(&self, v: &ItemView) -> Item {
        make_item(&self.interner, &self.extra, v)
    }

    /// The items on the belt's line, furthest along first in the way the list runs (the
    /// engine's `items` order), each with its uid.
    fn ordered(&self, b: &Belt) -> Vec<(Uid, Item)> {
        let mut views = Vec::new();
        self.lines.for_each(b.line, &mut |v| views.push(v));
        if b.positive {
            views.sort_by(|a, b| b.pos.total_cmp(&a.pos));
        } else {
            views.sort_by(|a, b| a.pos.total_cmp(&b.pos));
        }
        views.iter().map(|v| (v.uid, self.item(v))).collect()
    }

    /// The items on the belt at `controller` (its `items`), each with its uid.
    pub fn items(&self, controller: Pos) -> Option<Vec<(Uid, Item)>> {
        Some(self.ordered(self.belts.get(&controller)?))
    }

    fn place_item(&mut self, line: LineId, item: &Item) {
        if item.is_empty() || item.removing {
            return;
        }
        let (n, e) = self.intern(item);
        let uid = self.lines.place(line, n, &mut self.journal);
        self.extra.insert(uid, e);
        if let Some(c) = self.controller_of(line) {
            self.entered(c, uid, item);
        }
        if item.locked {
            self.lines.set_locked(line, uid, true, &mut self.journal);
        }
    }

    fn queue_item(&mut self, controller: Pos, item: Item) {
        if item.is_empty() || item.removing {
            return;
        }
        let Some(line) = self.line_of(controller) else {
            return;
        };
        let (n, e) = self.intern(&item);
        let uid = self.lines.queue_insert(line, n, &mut self.journal);
        self.extra.insert(uid, e);
        self.entered(controller, uid, &item);
        if let Some(b) = self.belts.get_mut(&controller) {
            b.queued.push((uid, item));
        }
    }

    /// Item `uid` is on the belt at `controller`, in the way of the next at its entrance.
    fn entered(&mut self, controller: Pos, uid: Uid, item: &Item) {
        if let Some(side) = item.inserted_from {
            self.fresh.entry(controller).or_default().push(Fresh {
                uid,
                segment: item.inserted_at,
                side,
                was: None,
            });
        }
    }

    /// Before the lines' tick: notes the entrances of the belts awake (`Gates`), and wakes the
    /// lines that waited for one open now.
    fn set_gates(&mut self) {
        let mut gates = self.gates.borrow_mut();
        let mut roused = Vec::new();
        let (belts, lines) = (&self.belts, &self.lines);
        self.fresh.retain(|c, fresh| {
            let Some(b) = belts.get(c) else {
                gates.forget(*c);
                roused.extend(gates.opened(*c));
                return false;
            };
            if !lines.is_awake(b.line) {
                return true;
            }
            fresh.sort_unstable_by_key(|f| f.uid.0);
            let mut near = Vec::new();
            // What the lines hand over this tick lands on the next, so an item on the move is
            // taken where this tick brings it, as Java's belt finds it: else every hand-over
            // would come a tick late. One that stood still stays where it is.
            let mut moves = Vec::new();
            let mut look = |uid: Uid, position: f32| {
                if let Ok(i) = fresh.binary_search_by_key(&uid.0, |f| f.uid.0) {
                    let f = fresh[i];
                    if gates::may_block(f.segment, b.positive, position) {
                        let next = position + f.was.map_or(0.0, |was| position - was);
                        moves.push((f.segment, f.side, next));
                        near.push(Fresh {
                            was: Some(position),
                            ..f
                        });
                    }
                }
            };
            lines.for_each(b.line, &mut |v| look(v.uid, v.pos));
            for (uid, i) in &b.queued {
                look(*uid, i.position);
            }
            *fresh = near;
            gates.set(*c, b.positive, moves);
            roused.extend(gates.opened(*c));
            !fresh.is_empty()
        });
        drop(gates);
        for line in roused {
            self.lines.rouse(line);
        }
    }

    /// Accounts for the journal records written since the last call: an item the old world
    /// made that landed takes its side data (by its tag), a stack that left a line gives back
    /// its key and drops its side data.
    ///
    /// A machine's output the machine made locked (a press's, `BeltPressingCallbacks`) is locked
    /// again once it landed: the core lands every insert free, and a free one past the press's
    /// centre would roll on while the press still runs, letting the next stack reach the press
    /// mid-cycle (held, then let go unpressed when the cycle ends).
    pub fn settle(&mut self) {
        let mut lock = Vec::new();
        for r in &self.journal.records[self.settled..] {
            match r {
                Record::Inserted { line, uid, tag, .. } if *tag != 0 => {
                    if let Some((_, id, i)) = self.tagged.remove(tag) {
                        if i.locked {
                            lock.push((*line, *uid));
                        }
                        self.extra.insert(*uid, extra_of(id, &i));
                        if let (Some(c), Some(side)) = (self.by_line.get(line), i.inserted_from) {
                            let fresh = self.fresh.entry(*c).or_default();
                            fresh.push(Fresh {
                                uid: *uid,
                                segment: i.inserted_at,
                                side,
                                was: None,
                            });
                        }
                    }
                }
                Record::Removed { uid, .. } => {
                    if let Some(e) = self.extra.remove(uid) {
                        self.interner.release(e.item);
                    }
                }
                _ => {}
            }
        }
        for (line, uid) in lock {
            self.lines.set_locked(line, uid, true, &mut self.journal);
        }
        self.settled = self.journal.records.len();
    }

    /// The journal since the last call, settled.
    pub fn take_records(&mut self) -> Vec<Record> {
        self.settle();
        self.settled = 0;
        self.journal.drain().collect()
    }

    /// After the lines' tick: every queued insert is on its line now.
    pub fn landed(&mut self) {
        for b in self.belts.values_mut() {
            b.queued.clear();
        }
    }

    /// Runs `f` with the surroundings adapter over `world`, as the lines' tick does.
    #[cfg_attr(not(test), allow(dead_code))] // The side tests drive callbacks through it.
    pub fn with_adapter<R>(
        &mut self,
        world: &mut dyn OldWorld,
        f: impl FnOnce(&mut Adapter<'_, '_>) -> R,
    ) -> R {
        let mut a = Adapter {
            parts: Parts {
                belts: &self.belts,
                interner: &mut self.interner,
                extra: &mut self.extra,
                by_line: &self.by_line,
                tagged: &mut self.tagged,
                next_tag: &mut self.next_tag,
                gates: &self.gates,
            },
            world,
        };
        let r = f(&mut a);
        self.settle();
        r
    }

    /// One tick of every awake line, its surroundings answered by `world`. Then every queued
    /// insert is on its line, what the old world made and the core landed has its side data,
    /// and what `hold_externally` held is let go.
    pub fn tick(&mut self, world: &mut dyn OldWorld) {
        self.set_gates();
        let mut a = Adapter {
            parts: Parts {
                belts: &self.belts,
                interner: &mut self.interner,
                extra: &mut self.extra,
                by_line: &self.by_line,
                tagged: &mut self.tagged,
                next_tag: &mut self.next_tag,
                gates: &self.gates,
            },
            world,
        };
        self.lines.tick(&mut a, &mut self.journal);
        self.landed();
        for (line, uid) in std::mem::take(&mut self.held) {
            self.lines.hold_externally(line, uid, false);
            if let Some(e) = self.extra.get_mut(&uid) {
                e.held_externally = false;
            }
        }
        self.settle();
    }

    /// The belt at `controller` became live with `items`.
    pub fn attach(&mut self, controller: Pos, items: Inventory) {
        if self.belts.contains_key(&controller) {
            // Not expected: the engine detaches first. Keep what was there with the new items.
            let old = self.detach(controller).unwrap_or_default();
            debug_assert!(
                old.is_empty(),
                "attached over a live belt at {controller:?}"
            );
        }
        let line = self.lines.create(LineShape {
            controller,
            length: 0,
            facing: Dir::North,
            slope: Slope::Horizontal,
        });
        self.belts.insert(
            controller,
            Belt {
                line,
                positive: items.positive,
                queued: Vec::new(),
                shaped: false,
            },
        );
        self.by_line.insert(line, controller);
        for i in &items.items {
            self.place_item(line, i);
        }
        for i in to_insert_of(&items) {
            self.queue_item(controller, i);
        }
        self.settle();
    }

    /// A projected belt can be between conversion and landing. A converted
    /// output moves once before the adapter restores its lock via the tag.
    #[cfg(feature = "math-shadow")]
    pub(crate) fn attach_projected(&mut self, controller: Pos, items: Inventory) {
        let pending = to_insert_of(&items);
        self.attach(
            controller,
            Inventory::from_saved(items.items, items.positive),
        );
        let line = self.belts[&controller].line;
        for i in pending {
            if !i.locked {
                self.queue_item(controller, i);
                continue;
            }
            let id = self.interner.intern(&i.item);
            let tag = self.next_tag;
            self.next_tag = tag.wrapping_add(1).max(1);
            self.lines
                .queue_insert(line, new_item(id, &i, tag), &mut self.journal);
            self.tagged.insert(tag, (line, id, i));
        }
    }

    /// The belt at `controller` stopped being live: its items.
    pub fn detach(&mut self, controller: Pos) -> Option<Inventory> {
        let items = self.export(controller)?;
        let b = self.belts.remove(&controller)?;
        let line = b.line;
        self.by_line.remove(&line);
        // Its entrances are forgotten, and who waited there woken, before the next tick.
        self.fresh.entry(controller).or_default().clear();
        self.lines.remove(line, &mut self.journal);
        self.settle();
        // Queued inserts and outputs the core has not landed never were on the line: no
        // `Removed` gives their keys back. They are in `items`, as `to_insert`.
        for (uid, _) in &b.queued {
            if let Some(e) = self.extra.remove(uid) {
                self.interner.release(e.item);
            }
        }
        let interner = &mut self.interner;
        self.tagged.retain(|_, (l, id, _)| {
            let keep = *l != line;
            if !keep {
                interner.release(*id);
            }
            keep
        });
        self.held.retain(|(l, _)| *l != line);
        Some(items)
    }

    /// A copy of the items of the belt at `controller`, as the engine's `Inventory`.
    pub fn export(&self, controller: Pos) -> Option<Inventory> {
        let b = self.belts.get(&controller)?;
        let items = self.ordered(b).into_iter().map(|(_, i)| i).collect();
        let mut inv = Inventory::from_saved(items, b.positive);
        for (_, q) in &b.queued {
            inv.add(q.clone());
        }
        for i in self.made_on(b.line) {
            inv.add(i.clone());
        }
        Some(inv)
    }

    /// `getStackAtOffset` on what `export` would hold, read in place: the first of the line's
    /// items within segment `offset` in the list's order (queued ones are not on the belt yet).
    pub fn stack_at(&self, controller: Pos, offset: i32) -> Option<Item> {
        let b = self.belts.get(&controller)?;
        let (min, max) = (offset as f32, offset as f32 + 1.0);
        let mut best: Option<ItemView> = None;
        self.lines.for_each(b.line, &mut |v| {
            if v.pos <= max
                && v.pos > min
                && best.as_ref().is_none_or(|x| {
                    if b.positive {
                        v.pos > x.pos
                    } else {
                        v.pos < x.pos
                    }
                })
            {
                best = Some(v);
            }
        });
        best.map(|v| self.item(&v))
    }

    /// What the old world made on `line` that the core has not landed yet, oldest first.
    fn made_on(&self, line: LineId) -> Vec<&Item> {
        let mut made: Vec<(u32, &Item)> = self
            .tagged
            .iter()
            .filter(|(_, (l, _, _))| *l == line)
            .map(|(t, (_, _, i))| (*t, i))
            .collect();
        made.sort_by_key(|(t, _)| *t);
        made.into_iter().map(|(_, i)| i).collect()
    }

    /// Whether the belt at `controller` has nothing to move or insert.
    pub fn is_empty(&self, controller: Pos) -> bool {
        let Some(b) = self.belts.get(&controller) else {
            return true;
        };
        let mut any = false;
        self.lines.for_each(b.line, &mut |_| any = true);
        !any && b.queued.is_empty() && self.made_on(b.line).is_empty()
    }

    /// `BeltInventory.addItem` for each.
    pub fn add_all(&mut self, controller: Pos, items: Vec<Item>) {
        if !self.belts.contains_key(&controller) {
            return;
        }
        for i in items {
            self.queue_item(controller, i);
        }
        self.settle();
    }

    /// Edits the items on the belt (`getTransportedItems`). What changed replaces what was on
    /// the line. Whether the belt is here.
    pub fn edit(&mut self, controller: Pos, f: &mut dyn FnMut(&mut Vec<Item>)) -> bool {
        let Some(b) = self.belts.get(&controller) else {
            return false;
        };
        let line = b.line;
        let before = self.ordered(b);
        let mut items: Vec<Item> = before.iter().map(|(_, i)| i.clone()).collect();
        f(&mut items);
        if items.len() == before.len() && items.iter().zip(&before).all(|(a, (_, b))| a == b) {
            return true;
        }
        for (uid, _) in &before {
            take_off(&mut self.lines, line, *uid, &mut self.journal);
        }
        self.settle();
        for i in &items {
            self.place_item(line, i);
        }
        self.settle();
        true
    }

    /// `Inventory::extract_at`: up to `amount` of the stack at segment `offset`.
    pub fn extract_at(
        &mut self,
        controller: Pos,
        offset: i32,
        amount: u8,
        simulate: bool,
    ) -> Option<(String, u8)> {
        if amount == 0 {
            return None;
        }
        let b = self.belts.get(&controller)?;
        let line = b.line;
        let (min, max) = (offset as f32, offset as f32 + 1.0);
        let (uid, item) = self
            .ordered(b)
            .into_iter()
            .find(|(_, s)| s.position <= max && s.position > min)?;
        let taken = amount.min(item.count);
        if simulate || taken == 0 {
            return Some((item.item, taken));
        }
        self.lines.extract(line, uid, taken, &mut self.journal);
        self.settle();
        Some((item.item, taken))
    }

    /// Removes the item at `index` (the engine's `items` order) if it is still `expected`.
    pub fn take_at(&mut self, controller: Pos, index: usize, expected: &Item) -> bool {
        let Some(b) = self.belts.get(&controller) else {
            return false;
        };
        let line = b.line;
        let Some((uid, item)) = self.ordered(b).into_iter().nth(index) else {
            return false;
        };
        if &item != expected {
            return false;
        }
        let took = take_off(&mut self.lines, line, uid, &mut self.journal);
        self.settle();
        took
    }

    /// `canInsertAtFromSide` on the belt at `controller`.
    pub fn can_insert_at_from_side(
        &self,
        controller: Pos,
        segment: i32,
        side: EDir,
        movement: EDir,
    ) -> bool {
        // `BeltInventory.canInsertAtFromSide` over what `export` would hold (the line's items,
        // the queued ones and those made on it), read in place: a hopper over a full belt asks
        // every tick.
        let Some(b) = self.belts.get(&controller) else {
            return false;
        };
        if movement == side.opposite() {
            return false;
        }
        let mut at = segment as f32;
        if movement != side {
            at += 0.5;
        } else if !b.positive {
            at += 1.0;
        }
        let positive = b.positive;
        let blocking = |inserted_at: i32, from: Option<EDir>, position: f32| {
            inserted_at == segment
                && from == Some(side)
                && if positive {
                    position <= at + 1.0
                } else {
                    position >= at - 1.0
                }
        };
        let mut blocked = false;
        self.lines.for_each(b.line, &mut |v| {
            blocked = blocked
                || self
                    .extra
                    .get(&v.uid)
                    .is_some_and(|e| blocking(e.inserted_at, e.inserted_from, v.pos));
        });
        !blocked
            && !b
                .queued
                .iter()
                .any(|(_, i)| blocking(i.inserted_at, i.inserted_from, i.position))
            && !self.tagged.values().any(|(line, _, i)| {
                *line == b.line && blocking(i.inserted_at, i.inserted_from, i.position)
            })
    }

    /// `ItemHandlerBeltSegment.insertItem` from above on segment `index`.
    pub fn tx_insert(&mut self, controller: Pos, index: i32, movement: EDir, item: Item) -> bool {
        if item.is_empty()
            || item.removing
            || !self.can_insert_at_from_side(controller, index, EDir::Up, movement)
        {
            return false;
        }
        self.queue_item(controller, item);
        self.settle();
        true
    }

    /// `BeltInventory.ejectAll`: every item on the line leaves it (queued ones stay).
    pub fn eject_all(&mut self, controller: Pos) -> Vec<Item> {
        let Some(b) = self.belts.get(&controller) else {
            return Vec::new();
        };
        let line = b.line;
        let all = self.ordered(b);
        for (uid, _) in &all {
            take_off(&mut self.lines, line, *uid, &mut self.journal);
        }
        self.settle();
        all.into_iter().map(|(_, i)| i).collect()
    }

    /// `BeltPoint.keepAlive`: the first item within .51 of `centre` stays still for a tick.
    pub fn hold_externally(&mut self, controller: Pos, centre: f32) {
        let Some(b) = self.belts.get(&controller) else {
            return;
        };
        let line = b.line;
        let found = self
            .ordered(b)
            .into_iter()
            .find(|(_, s)| (s.position - centre).abs() < 0.51)
            .map(|(uid, _)| uid);
        if let Some(uid) = found {
            self.lines.hold_externally(line, uid, true);
            self.held.push((line, uid));
            if let Some(e) = self.extra.get_mut(&uid) {
                e.held_externally = true;
            }
        }
    }

    /// `Inventory::take_within`: every item within `max` of `position` leaves the belt, for
    /// the caller.
    pub fn take_within(&mut self, controller: Pos, position: f32, max: f32) -> Vec<Item> {
        let Some(b) = self.belts.get(&controller) else {
            return Vec::new();
        };
        let line = b.line;
        let mut taken = Vec::new();
        for (uid, i) in self.ordered(b) {
            if (position - i.position).abs() >= max {
                continue;
            }
            take_off(&mut self.lines, line, uid, &mut self.journal);
            taken.push(i);
        }
        self.settle();
        taken
    }

    /// `Inventory::apply_within`: `f` processes each item within `max` of `position`. What it
    /// changes in an item is kept; one it converts leaves the line, its held output put back at
    /// the segment's middle and its outputs where it was, from the next tick. Whether anything
    /// was converted, and whether what a save keeps changed.
    pub fn apply_within(
        &mut self,
        controller: Pos,
        position: f32,
        max: f32,
        f: &mut dyn FnMut(&mut Item) -> Process,
    ) -> Option<(bool, bool)> {
        let b = self.belts.get(&controller)?;
        let (line, positive) = (b.line, b.positive);
        let mut dirty = false;
        let mut saved_changed = false;
        for (uid, before) in self.ordered(b) {
            if (position - before.position).abs() >= max {
                continue;
            }
            let mut i = before.clone();
            match f(&mut i) {
                Process::Convert { held, outputs } => {
                    dirty = true;
                    saved_changed = true;
                    take_off(&mut self.lines, line, uid, &mut self.journal);
                    if let Some(mut h) = held {
                        h.position = factory::lines::held_position(position as i32, positive);
                        self.queue_item(controller, h);
                    }
                    for o in outputs {
                        self.queue_item(controller, o);
                    }
                }
                _ => {
                    if i != before {
                        saved_changed |= !Inventory::from_saved(vec![i.clone()], positive)
                            .saved_eq(&Inventory::from_saved(vec![before], positive));
                        self.update(uid, &i);
                    }
                }
            }
        }
        self.settle();
        Some((dirty, saved_changed))
    }

    /// Writes back what a caller changed in item `uid` that lives in side data. A change to
    /// the key, count, position or offset is not expected here.
    fn update(&mut self, uid: Uid, i: &Item) {
        if let Some(e) = self.extra.get_mut(&uid) {
            e.angle = i.angle;
            e.inserted_at = i.inserted_at;
            e.inserted_from = i.inserted_from;
            e.fan = i.fan;
            e.progress = i.progress.clone();
            e.held_externally = i.held_externally;
            e.at_funnel = i.at_funnel;
            e.stalled = i.stalled;
        }
    }
}

/// The items `inv` still has to insert (its private `to_insert`): what `transported` adds to
/// `items`.
fn to_insert_of(inv: &Inventory) -> Vec<Item> {
    let mut all = inv.transported().items;
    for i in &inv.items {
        if let Some(p) = all.iter().position(|x| x == i) {
            all.remove(p);
        }
    }
    all
}

#[cfg(test)]
mod tests {
    use super::super::fake_lines::FakeLines;
    use super::*;

    pub(crate) fn rich_item(name: &str, count: u8, position: f32) -> Item {
        let mut i = Item::new(name, count, 90, false);
        i.position = position;
        i.side_offset = 0.125;
        i.inserted_at = 2;
        i.inserted_from = Some(EDir::West);
        i.fan = create_engine::fan::Progress {
            by: Some(create_engine::fan::Kind::Smoking),
            time: 17,
        };
        i.progress = Some(create_engine::sequenced::Progress {
            id: "create:precision_mechanism".into(),
            step: 3,
        });
        i.held_externally = true;
        i
    }

    fn sample() -> Inventory {
        let mut locked = rich_item("minecraft:iron_ingot", 4, 2.5);
        locked.locked = true;
        let mut inv = Inventory::from_saved(
            vec![locked, rich_item("minecraft:gold_ingot", 2, 0.75)],
            true,
        );
        inv.add(rich_item("minecraft:copper_ingot", 1, 0.5));
        inv
    }

    #[test]
    fn idle_belt_rejects_spent_items_before_the_first_tick() {
        let c = [1, 2, 3];
        let mut s = Store::<Lines>::default();
        let spent = rich_item("create:incomplete_track", 0, 1.5);
        let mut inv = Inventory::from_saved(vec![spent.clone()], true);
        inv.add(spent.clone());
        s.attach(c, inv);
        assert!(s.is_empty(c));
        assert!(!s.tx_insert(c, 1, EDir::South, spent.clone()));
        s.add_all(c, vec![spent.clone()]);
        s.edit(c, &mut |v| v.push(spent.clone()));
        assert!(s.is_empty(c));
        assert!(s.stack_at(c, 1).is_none());
        assert!(s.extract_at(c, 1, 1, true).is_none());
        assert!(s.detach(c).unwrap().is_empty());
    }

    #[test]
    fn attach_then_export_round_trips_every_field() {
        let mut s = Store::<FakeLines>::default();
        let c = [1, 2, 3];
        s.attach(c, sample());
        assert_eq!(s.export(c), Some(sample()));
        assert!(!s.is_empty(c));
        assert_eq!(s.detach(c), Some(sample()));
        assert_eq!(s.export(c), None);
        assert!(s.is_empty(c));
    }

    /// S1: the in-place `canInsertAtFromSide` answers as the exported inventory does, for
    /// every segment, side and way of moving, items on the line and queued alike.
    #[test]
    fn can_insert_at_from_side_answers_as_the_export_does() {
        let mut s = Store::<FakeLines>::default();
        let c = [0, 0, 0];
        let mut items = Vec::new();
        for (k, (seg, from, pos)) in [
            (1, Some(EDir::Up), 1.5),
            (2, Some(EDir::Up), 3.6),
            (3, Some(EDir::West), 3.5),
            (0, None, 0.2),
            (4, Some(EDir::Up), 2.9),
        ]
        .into_iter()
        .enumerate()
        {
            let mut i = rich_item("minecraft:iron_ingot", 1 + k as u8, pos);
            i.inserted_at = seg;
            i.inserted_from = from;
            items.push(i);
        }
        let mut inv = Inventory::from_saved(items, false);
        let mut queued = rich_item("minecraft:gold_ingot", 1, 5.5);
        queued.inserted_at = 5;
        queued.inserted_from = Some(EDir::Up);
        inv.add(queued);
        s.attach(c, inv);
        let dirs = [
            EDir::Up,
            EDir::Down,
            EDir::North,
            EDir::South,
            EDir::East,
            EDir::West,
        ];
        for speed in [0.0, 0.1, -0.1] {
            s.set_speed(c, speed);
            let export = s.export(c).unwrap();
            for segment in -1..7 {
                for side in dirs {
                    for movement in dirs {
                        assert_eq!(
                            s.can_insert_at_from_side(c, segment, side, movement),
                            export.can_insert_at_from_side(segment, side, movement),
                            "speed {speed} segment {segment} side {side:?} movement {movement:?}"
                        );
                    }
                }
            }
        }
        assert!(!s.can_insert_at_from_side([9, 9, 9], 0, EDir::Up, EDir::East));
    }

    /// S1: the in-place `getStackAtOffset` answers as the exported inventory does.
    #[test]
    fn stack_at_answers_as_the_export_does() {
        let mut s = Store::<FakeLines>::default();
        let c = [0, 0, 0];
        let inv = Inventory::from_saved(
            vec![
                rich_item("a", 1, 0.5),
                rich_item("b", 2, 1.0),
                rich_item("c", 3, 1.25),
                rich_item("d", 4, 1.75),
                rich_item("e", 5, 3.0),
            ],
            false,
        );
        s.attach(c, inv);
        for speed in [0.0, 0.1, -0.1] {
            s.set_speed(c, speed);
            let export = s.export(c).unwrap();
            for offset in -1..5 {
                assert_eq!(
                    s.stack_at(c, offset),
                    export.stack_at(offset).cloned(),
                    "speed {speed} offset {offset}"
                );
            }
        }
        assert_eq!(s.stack_at([9, 9, 9], 0), None);
    }

    #[test]
    fn export_follows_the_lists_direction() {
        let mut s = Store::<FakeLines>::default();
        let c = [0, 0, 0];
        let inv = Inventory::from_saved(
            vec![
                rich_item("a", 1, 0.5),
                rich_item("b", 1, 2.5),
                rich_item("c", 1, 1.5),
            ],
            false,
        );
        s.attach(c, inv);
        let order = |s: &Store<FakeLines>| -> Vec<String> {
            s.export(c)
                .unwrap()
                .items
                .into_iter()
                .map(|i| i.item)
                .collect()
        };
        assert_eq!(order(&s), ["a", "c", "b"]);
        assert!(s.set_speed(c, 0.1));
        assert_eq!(s.positive(c), Some(true));
        assert_eq!(order(&s), ["b", "c", "a"]);
        // The same direction again, or a stop, turns nothing.
        assert!(!s.set_speed(c, 0.2));
        assert!(!s.set_speed(c, 0.0));
        assert_eq!(s.positive(c), Some(true));
    }

    #[test]
    fn interner_refs_follow_stacks() {
        let mut s = Store::<FakeLines>::default();
        let c = [0, 0, 0];
        s.attach(
            c,
            Inventory::from_saved(vec![rich_item("k", 1, 0.5), rich_item("k", 2, 1.5)], false),
        );
        let id = s.interner.intern("k");
        s.interner.release(id);
        assert_eq!(s.interner.refs(id), 2);
        s.detach(c);
        assert_eq!(s.interner.refs(id), 0);
    }

    #[test]
    fn apply_within_converts_and_keeps_fan_progress() {
        let mut s = Store::<FakeLines>::default();
        let c = [0, 0, 0];
        let ore = rich_item("minecraft:raw_iron", 2, 1.5);
        let far = rich_item("minecraft:stone", 1, 3.5);
        s.attach(
            c,
            Inventory::from_saved(vec![far.clone(), ore.clone()], true),
        );
        // Advancing only: the fan's progress is kept, nothing converts.
        let r = s.apply_within(c, 1.5, 0.51, &mut |i| {
            i.fan.time += 5;
            Process::Pass
        });
        // Fan progress is not saved (`saved_eq`): nothing a save keeps changed.
        assert_eq!(r, Some((false, false)));
        let items = s.export(c).unwrap().items;
        assert_eq!(items[1].fan.time, ore.fan.time + 5);
        assert_eq!(items[0], far);
        // Converting: the ore leaves, the ingot is on the belt from the next tick.
        let r = s.apply_within(c, 1.5, 0.51, &mut |i| {
            let mut out = Item::new("minecraft:iron_ingot", i.count, 0, false);
            out.position = i.position;
            out.fan = i.fan;
            Process::Convert {
                held: None,
                outputs: vec![out],
            }
        });
        assert_eq!(r, Some((true, true)));
        let saved: Vec<(String, u8)> = s
            .export(c)
            .unwrap()
            .to_save()
            .items
            .into_iter()
            .map(|i| (i.item, i.count))
            .collect();
        assert_eq!(
            saved,
            [
                ("minecraft:stone".to_owned(), 1),
                ("minecraft:iron_ingot".to_owned(), 2)
            ]
        );
        let ore_id = s.interner.intern("minecraft:raw_iron");
        s.interner.release(ore_id);
        assert_eq!(s.interner.refs(ore_id), 0);
    }
}

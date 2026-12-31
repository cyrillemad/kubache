//! The client's copy of the lines it sees (design 4.8). It is built from snapshots, changed by
//! events in their numbered order, and moved by the store's own line tick between them: items
//! stop and leave only when the server says so, so at a line's end they wait for `Removed`.
//!
//! A missing number makes the line stale: its events are dropped, it keeps moving as it was, and
//! [`Replica::wants`] names it so the glue asks the server for a snapshot (again every
//! [`ASK_AGAIN_TICKS`] while none comes). Events of a line the copy does not know are asked for
//! the same way: a line built while the player watched reaches it whole.

use rustc_hash::FxHashMap;

use super::proto::{self, Event, Frame, Snapshot};
use crate::ids::{ItemId, LineId, Pos, Uid};
use crate::lines::{ItemView, LineShape};
use crate::surroundings::{Ending, FunnelOnBelt, Points, Process, Surroundings, TunnelStep};

/// What the copy needs of a line store. Uids are the store's own: the copy maps the server's.
pub trait Store {
    /// Opt in only for stores with Lines' UID, spacing and movement semantics.
    fn supports_deferred_motion(&self) -> bool {
        false
    }
    fn create(&mut self, shape: LineShape, speed: f32) -> LineId;
    fn remove(&mut self, line: LineId);
    fn set_speed(&mut self, line: LineId, speed: f32);
    /// Puts `item` on `line` now, at `item.pos`, locked as `item.locked`: its uid in the store.
    fn place(&mut self, line: LineId, item: &ItemView) -> Uid;
    fn take(&mut self, line: LineId, uid: Uid);
    /// Sets the item's count: its uid after (a store may have to put it on again).
    fn set_count(&mut self, line: LineId, uid: Uid, count: u8) -> Uid;
    /// Locks or unlocks the item, setting it at `pos`: its uid after.
    fn set_lock(&mut self, line: LineId, uid: Uid, locked: bool, pos: f32) -> Uid;
    /// The line's items, from its start, into `out` (cleared first).
    fn items(&self, line: LineId, out: &mut Vec<ItemView>);
    fn tick(&mut self, world: &mut dyn Surroundings);
}

/// A boxed store, so the glue can hold any (`Lines` in game, the test double in tests).
impl<S: Store + ?Sized> Store for Box<S> {
    fn supports_deferred_motion(&self) -> bool {
        (**self).supports_deferred_motion()
    }
    fn create(&mut self, shape: LineShape, speed: f32) -> LineId {
        (**self).create(shape, speed)
    }
    fn remove(&mut self, line: LineId) {
        (**self).remove(line)
    }
    fn set_speed(&mut self, line: LineId, speed: f32) {
        (**self).set_speed(line, speed)
    }
    fn place(&mut self, line: LineId, item: &ItemView) -> Uid {
        (**self).place(line, item)
    }
    fn take(&mut self, line: LineId, uid: Uid) {
        (**self).take(line, uid)
    }
    fn set_count(&mut self, line: LineId, uid: Uid, count: u8) -> Uid {
        (**self).set_count(line, uid, count)
    }
    fn set_lock(&mut self, line: LineId, uid: Uid, locked: bool, pos: f32) -> Uid {
        (**self).set_lock(line, uid, locked, pos)
    }
    fn items(&self, line: LineId, out: &mut Vec<ItemView>) {
        (**self).items(line, out)
    }
    fn tick(&mut self, world: &mut dyn Surroundings) {
        (**self).tick(world)
    }
}

/// A client's surroundings: items wait at a line's end for the server's word, a locked item is
/// held where it is until the server unlocks it, nothing else acts.
///
/// The end answers `Insert` and takes nothing: the line's tick then stops items 0.25 short of
/// the end (`Insert`'s margin) and never takes one off. The server's end may be `Eject` (its
/// items run on to the end) or `Blocked` (they stop 0.45 short): the copy is up to 0.25 off at
/// the end until `Removed` or the next snapshot.
pub struct HoldAtEnd;

impl Surroundings for HoldAtEnd {
    fn ending(&mut self, _: LineId) -> Ending {
        Ending::Insert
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
    /// Machines everywhere (a locked item is asked about, and held), no funnels or tunnels.
    fn points(&mut self, _: LineId) -> Points {
        Points {
            machines: u32::MAX,
            funnels: 0,
            tunnels: 0,
        }
    }
}

/// Client ticks between two requests for the same line's snapshot.
pub const ASK_AGAIN_TICKS: u64 = 40;

/// While present, the store holds only an empty line. The snapshot owns the
/// stacks. Longitudinal positions stay anchored, only lateral easing is cached.
struct Deferred {
    items: std::cell::RefCell<Vec<ItemView>>,
    eased: std::cell::Cell<u64>,
    speed: f32,
}

impl Deferred {
    fn capture(s: &mut Snapshot) -> Option<Box<Self>> {
        let mut seen = rustc_hash::FxHashSet::default();
        if s.items
            .iter()
            .any(|i| !i.side.is_finite() || !seen.insert(i.uid))
        {
            return None;
        }
        let mut items = std::mem::take(&mut s.items);
        items.sort_unstable_by(|a, b| a.pos.total_cmp(&b.pos));
        Some(Box::new(Self {
            items: std::cell::RefCell::new(items),
            eased: std::cell::Cell::new(0),
            speed: s.speed,
        }))
    }

    fn read(&self, age: u64, mut emit: impl FnMut(ItemView, f32)) {
        debug_assert!(self.eased.get() <= age && age <= super::server::SAFETY_TICKS);
        // Flow guarantees that both products and sums are exact on its lattice.
        let dx = self.speed * age as f32;
        let before = self.speed * age.saturating_sub(1) as f32;
        let start = self.eased.get();
        for item in self.items.borrow_mut().iter_mut() {
            for _ in start..age {
                let next = crate::lines::eased_side(item.uid, item.side, self.speed);
                if next == item.side {
                    break;
                }
                item.side = next;
            }
            emit(
                ItemView {
                    pos: item.pos + dx,
                    ..*item
                },
                item.pos + before,
            );
        }
        self.eased.set(age);
    }
}

struct Known {
    deferred: Option<Box<Deferred>>,
    anchor: Option<Box<super::flow::Flow>>,
    installed: u64,
    local: LineId,
    shape: LineShape,
    /// The number of the next event expected.
    next: u32,
    stale: bool,
    /// The client tick it was last asked for.
    asked: Option<u64>,
    /// Server uid to the store's, and back.
    uids: FxHashMap<Uid, Uid>,
    back: FxHashMap<Uid, Uid>,
    /// Where each item (store uid) was before the last tick.
    prev: FxHashMap<Uid, f32>,
}

impl Known {
    fn materialize(&mut self, store: &mut impl Store, now: u64, stats: &mut Option<MotionStats>) {
        let Some(d) = self.deferred.take() else {
            return;
        };
        d.read(now - self.installed, |item, prev| {
            let mine = store.place(self.local, &item);
            self.uids.insert(item.uid, mine);
            self.back.insert(mine, item.uid);
            self.prev.insert(mine, prev);
        });
        if let Some(stats) = stats {
            stats.materialized += 1;
        }
    }

    /// Server item `server`, the store's `old`, is the store's `new` now.
    fn remap(&mut self, server: Uid, old: Uid, new: Uid) {
        if old != new {
            self.back.remove(&old);
            self.uids.insert(server, new);
            self.back.insert(new, server);
            if let Some(p) = self.prev.remove(&old) {
                self.prev.insert(new, p);
            }
        }
    }
}

#[derive(Default, Debug, Clone, Copy)]
pub struct MotionStats {
    pub anchors: u64,
    pub deferred: u64,
    pub skipped_stack_ticks: u64,
    pub materialized: u64,
    pub compared: u64,
    pub divergent: u64,
    pub expired: u64,
    pub max_tick_drift: u64,
    pub max_position_error: f32,
    pub clock_requests: u64,
    pub clock_replies: u64,
    pub arrival_samples: u64,
    pub max_arrival_error: f32,
}

pub struct Replica<S: Store> {
    telemetry: Option<MotionStats>,
    clock: super::flow::Clock,
    playback: Option<super::playback::Playback>,
    moving_anchor: bool,
    lazy: bool,
    store: S,
    /// By the server's line id.
    lines: FxHashMap<LineId, Known>,
    by_controller: FxHashMap<Pos, LineId>,
    keys: FxHashMap<ItemId, Box<str>>,
    /// Lines whose events came before any snapshot, with the tick last asked for.
    unknown: FxHashMap<LineId, Option<u64>>,
    ticks: u64,
    /// The server tick of the last message.
    pub server_tick: u64,
    scratch: Vec<ItemView>,
}

impl<S: Store> Replica<S> {
    pub fn new(store: S) -> Self {
        Replica {
            telemetry: None,
            clock: Default::default(),
            playback: None,
            moving_anchor: false,
            lazy: false,
            store,
            lines: FxHashMap::default(),
            by_controller: FxHashMap::default(),
            keys: FxHashMap::default(),
            unknown: FxHashMap::default(),
            ticks: 0,
            server_tick: 0,
            scratch: Vec::new(),
        }
    }

    /// Opt-in only. A peer without the clock extension keeps regular views.
    pub fn sync_motion(&mut self) {
        self.playback = Some(Default::default());
    }

    pub fn clock_request(&mut self) -> Option<[u8; 8]> {
        if !self.moving_anchor {
            return None;
        }
        let packet = self.playback.as_mut()?.poll(self.ticks)?;
        if let Some(stats) = &mut self.telemetry {
            stats.clock_requests += 1;
        }
        Some(packet)
    }

    pub fn clock_response(&mut self, bytes: &[u8]) -> bool {
        let accepted = self
            .playback
            .as_mut()
            .is_some_and(|p| p.receive(self.ticks, bytes));
        if let Some(stats) = &mut self.telemetry {
            stats.clock_replies += u64::from(accepted);
        }
        accepted
    }

    /// Project proven free segments on demand when driven by tick_display.
    /// The raw store omits deferred stacks. Read them via view or display_view.
    pub fn defer_motion(&mut self) {
        self.lazy = self.store.supports_deferred_motion();
    }

    pub fn monitor_motion(&mut self) {
        self.telemetry = Some(MotionStats::default());
    }

    pub fn motion_stats(&self) -> Option<MotionStats> {
        self.telemetry
    }

    pub fn store(&self) -> &S {
        &self.store
    }

    /// Applies one message from the server; false when it is malformed (then nothing changed).
    pub fn apply(&mut self, bytes: &[u8]) -> bool {
        let Some(m) = proto::decode(bytes) else {
            return false;
        };
        if let Some(stats) = &mut self.telemetry
            && let Some(drift) = self.clock.observe(m.tick, self.ticks)
        {
            stats.max_tick_drift = stats.max_tick_drift.max(drift.unsigned_abs());
        }
        self.server_tick = m.tick;
        for f in m.frames {
            match f {
                Frame::Reset => self.reset(),
                Frame::Key { id, key } => {
                    self.keys.insert(id, key.into());
                }
                Frame::Line(s) => self.install(s),
                Frame::Events {
                    line,
                    first,
                    events,
                } => self.events(line, first, events),
                Frame::Gone { line } => {
                    self.unknown.remove(&line);
                    self.drop_line(line);
                }
            }
        }
        true
    }

    fn drop_line(&mut self, line: LineId) {
        if let Some(k) = self.lines.remove(&line) {
            self.store.remove(k.local);
            if self.by_controller.get(&k.shape.controller) == Some(&line) {
                self.by_controller.remove(&k.shape.controller);
            }
        }
    }

    fn install(&mut self, mut s: Snapshot) {
        // Read-only comparison at the packet tick, before replacing the line.
        // Never extrapolate through an intervening event, gap or new generation.
        let mut anchor = None;
        if let Some(stats) = &mut self.telemetry {
            if let Some(k) = self.lines.get(&s.line)
                && !k.stale
                && k.next == s.seq
                && k.shape == s.shape
                && let Some(old) = &k.anchor
            {
                // Measure the uncorrected local replica at packet arrival
                // separately. This includes latency and local tick skew.
                if let Some(d) = &k.deferred {
                    self.scratch.clear();
                    d.read(self.ticks - k.installed, |v, _| self.scratch.push(v));
                } else {
                    self.store.items(k.local, &mut self.scratch);
                }
                for item in &self.scratch {
                    let uid = k.back.get(&item.uid).copied().unwrap_or(item.uid);
                    if let Some(remote) = s.items.iter().find(|v| v.uid == uid) {
                        stats.arrival_samples += 1;
                        stats.max_arrival_error =
                            stats.max_arrival_error.max((item.pos - remote.pos).abs());
                    }
                }
                if let Some(items) = old.positions(self.server_tick) {
                    let expected: FxHashMap<_, _> = items.collect();
                    stats.compared += 1;
                    let mut different = expected.len() != s.items.len();
                    for item in &s.items {
                        if let Some(&x) = expected.get(&item.uid) {
                            let error = (x - item.pos).abs();
                            stats.max_position_error = stats.max_position_error.max(error);
                            different |= x != item.pos;
                        } else {
                            different = true;
                        }
                    }
                    stats.divergent += u64::from(different);
                } else {
                    stats.expired += 1;
                }
            }
        }
        if self.lazy || self.playback.is_some() || self.telemetry.is_some() {
            anchor = super::flow::Flow::capture_client(
                &s,
                self.server_tick,
                self.server_tick.saturating_add(super::server::SAFETY_TICKS),
            )
            .map(Box::new);
            if let Some(stats) = &mut self.telemetry {
                stats.anchors += u64::from(anchor.is_some());
            }
        }
        self.unknown.remove(&s.line);
        if let Some(&other) = self.by_controller.get(&s.shape.controller)
            && other != s.line
        {
            self.drop_line(other);
        }
        self.drop_line(s.line);
        let local = self.store.create(s.shape, s.speed);
        let deferred = if self.lazy {
            anchor.as_deref().and_then(|_| Deferred::capture(&mut s))
        } else {
            None
        };
        if deferred.is_some()
            && let Some(stats) = &mut self.telemetry
        {
            stats.deferred += 1;
        }
        let mut k = Known {
            deferred,
            anchor,
            installed: self.ticks,
            local,
            shape: s.shape,
            next: s.seq,
            stale: false,
            asked: None,
            uids: FxHashMap::default(),
            back: FxHashMap::default(),
            prev: FxHashMap::default(),
        };
        for item in &s.items {
            let mine = self.store.place(local, item);
            k.uids.insert(item.uid, mine);
            k.back.insert(mine, item.uid);
        }
        self.by_controller.insert(s.shape.controller, s.line);
        self.lines.insert(s.line, k);
    }

    fn events(&mut self, line: LineId, first: u32, events: Vec<Event>) {
        let Some(k) = self.lines.get_mut(&line) else {
            self.unknown.entry(line).or_insert(None);
            return;
        };
        if k.stale {
            return;
        }
        let ahead = first.wrapping_sub(k.next) as i32;
        let skip = ahead.unsigned_abs() as usize;
        if ahead <= 0 && skip >= events.len() {
            return; // all in the snapshot already
        }
        k.materialize(&mut self.store, self.ticks, &mut self.telemetry);
        k.anchor = None;
        if ahead > 0 {
            // Numbers between were missed.
            k.stale = true;
            return;
        }
        let n = events.len() as u32;
        for e in &events[skip..] {
            apply_event(&mut self.store, k, e);
        }
        k.next = first.wrapping_add(n);
    }

    /// One client tick: remembers where each item is, then moves the lines.
    pub fn tick(&mut self, world: &mut dyn Surroundings) {
        self.tick_inner(world, false);
    }

    /// Only this path guarantees no world interaction before the insertion stop.
    pub fn tick_display(&mut self) {
        self.tick_inner(&mut HoldAtEnd, true);
    }

    fn tick_inner(&mut self, world: &mut dyn Surroundings, display: bool) {
        self.ticks += 1;
        if let Some(p) = &mut self.playback {
            p.advance(self.ticks);
        }
        self.moving_anchor = false;
        for k in self.lines.values_mut() {
            let covered = k
                .anchor
                .as_ref()
                .is_some_and(|a| a.covers_age(self.ticks - k.installed));
            self.moving_anchor |= self.playback.is_some() && covered;
            if let Some(d) = &k.deferred {
                if display && covered {
                    if let Some(stats) = &mut self.telemetry {
                        stats.skipped_stack_ticks += d.items.borrow().len() as u64;
                    }
                    continue;
                }
                // Recreate the pre-step state, then let the normal tick see contact.
                k.materialize(&mut self.store, self.ticks - 1, &mut self.telemetry);
            }
            self.store.items(k.local, &mut self.scratch);
            k.prev.clear();
            k.prev.extend(self.scratch.iter().map(|i| (i.uid, i.pos)));
        }
        self.store.tick(world);
    }

    /// The line drawn at `controller`: its shape, and into `out` its items (with the server's
    /// uids) each with where it was a tick ago.
    pub fn view(&self, controller: Pos, out: &mut Vec<(ItemView, f32)>) -> Option<LineShape> {
        out.clear();
        let k = &self.lines[self.by_controller.get(&controller)?];
        if let Some(d) = &k.deferred {
            d.read(self.ticks - k.installed, |item, prev| {
                out.push((item, prev))
            });
            return Some(k.shape);
        }
        let mut items = Vec::new();
        self.store.items(k.local, &mut items);
        out.extend(items.into_iter().map(|mut i| {
            let prev = k.prev.get(&i.uid).copied().unwrap_or(i.pos);
            i.uid = k.back.get(&i.uid).copied().unwrap_or(i.uid);
            (i, prev)
        }));
        Some(k.shape)
    }

    /// Rendering only. The underlying copy and item ownership never change.
    pub fn display_view(
        &self,
        controller: Pos,
        out: &mut Vec<(ItemView, f32)>,
    ) -> Option<LineShape> {
        let shape = self.view(controller, out)?;
        if let Some(frame) = self.playback.as_ref().and_then(|p| p.frame())
            && let Some(k) = self
                .by_controller
                .get(&controller)
                .and_then(|id| self.lines.get(id))
            && let Some(anchor) = &k.anchor
        {
            anchor.retime(self.ticks - k.installed, frame, out);
        }
        Some(shape)
    }

    /// The key item number `id` means, as the server last said.
    pub fn key(&self, id: ItemId) -> Option<&str> {
        self.keys.get(&id).map(|k| &**k)
    }

    /// Whether the line drawn at `controller` carries anything.
    pub fn carrying(&self, controller: Pos) -> bool {
        let Some(k) = self.by_controller.get(&controller).map(|l| &self.lines[l]) else {
            return false;
        };
        if k.deferred.is_some() {
            return true;
        }
        let mut items = Vec::new();
        self.store.items(k.local, &mut items);
        !items.is_empty()
    }

    /// The lines to ask the server a snapshot of now: stale ones and ones only heard of, each
    /// at most once per [`ASK_AGAIN_TICKS`].
    pub fn wants(&mut self) -> Vec<LineId> {
        let now = self.ticks;
        let due = |asked: &mut Option<u64>| {
            let go = asked.is_none_or(|t| now >= t + ASK_AGAIN_TICKS);
            if go {
                *asked = Some(now);
            }
            go
        };
        let mut out: Vec<LineId> = self
            .lines
            .iter_mut()
            .filter(|(_, k)| k.stale)
            .filter_map(|(l, k)| due(&mut k.asked).then_some(*l))
            .collect();
        out.extend(
            self.unknown
                .iter_mut()
                .filter_map(|(l, asked)| due(asked).then_some(*l)),
        );
        out.sort_by_key(|l| (l.index, l.generation));
        out
    }

    pub fn is_stale(&self, line: LineId) -> bool {
        self.lines.get(&line).is_some_and(|k| k.stale)
    }

    /// The lines whose controller is in `column` (a chunk the client unloaded).
    pub fn forget_column(&mut self, column: [i32; 2]) {
        let gone: Vec<LineId> = self
            .by_controller
            .iter()
            .filter(|(c, _)| [c[0] >> 4, c[2] >> 4] == column)
            .map(|(_, l)| *l)
            .collect();
        for l in gone {
            self.drop_line(l);
        }
    }

    /// Forgets every line and key.
    pub fn reset(&mut self) {
        self.clock = Default::default();
        self.moving_anchor = false;
        if let Some(p) = &mut self.playback {
            *p = Default::default();
        }
        let all: Vec<LineId> = self.lines.keys().copied().collect();
        for l in all {
            self.drop_line(l);
        }
        self.keys.clear();
        self.unknown.clear();
    }

    /// How many lines the copy holds.
    pub fn len(&self) -> usize {
        self.lines.len()
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }
}

fn apply_event<S: Store>(store: &mut S, k: &mut Known, e: &Event) {
    match *e {
        Event::Inserted {
            uid,
            item,
            count,
            pos,
            side,
        } => {
            if let Some(old) = k.uids.remove(&uid) {
                k.back.remove(&old);
                store.take(k.local, old);
            }
            let mine = store.place(
                k.local,
                &ItemView {
                    uid,
                    item,
                    count,
                    pos,
                    side,
                    locked: false,
                },
            );
            k.uids.insert(uid, mine);
            k.back.insert(mine, uid);
        }
        Event::Removed { uid } => {
            if let Some(mine) = k.uids.remove(&uid) {
                k.back.remove(&mine);
                store.take(k.local, mine);
            }
        }
        Event::Count { uid, count } => {
            if let Some(&mine) = k.uids.get(&uid) {
                let now = store.set_count(k.local, mine, count);
                k.remap(uid, mine, now);
            }
        }
        Event::Locked { uid, pos } | Event::Unlocked { uid, pos } => {
            if let Some(&mine) = k.uids.get(&uid) {
                let now = store.set_lock(k.local, mine, matches!(e, Event::Locked { .. }), pos);
                k.remap(uid, mine, now);
            }
        }
        Event::Speed { speed } => store.set_speed(k.local, speed),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::{Dir, Slope};
    use crate::journal::Journal;
    use crate::net::double::TestLines;
    use crate::net::proto::encode;
    use crate::net::server::{Dictionary, Publisher, View};

    const CLIENT_UIDS: u32 = 1_000_000;

    fn client() -> Replica<TestLines> {
        Replica::new(TestLines::with_uids_from(CLIENT_UIDS))
    }

    fn line(index: u32) -> LineId {
        LineId {
            index,
            generation: 0,
        }
    }

    fn shape(x: i32) -> LineShape {
        LineShape {
            controller: [x, 64, 0],
            length: 10,
            facing: Dir::East,
            slope: Slope::Horizontal,
        }
    }

    fn item(uid: u32, pos: f32) -> ItemView {
        ItemView {
            uid: Uid(uid),
            item: ItemId(0),
            count: 1,
            pos,
            side: 0.0,
            locked: false,
        }
    }

    fn snap(index: u32, seq: u32, items: Vec<ItemView>) -> Frame {
        Frame::Line(Snapshot {
            line: line(index),
            seq,
            shape: shape(index as i32 * 16),
            speed: 0.0,
            items,
        })
    }

    fn ev(index: u32, first: u32, events: Vec<Event>) -> Frame {
        Frame::Events {
            line: line(index),
            first,
            events,
        }
    }

    fn uids(r: &Replica<TestLines>, controller: Pos) -> Vec<(u32, f32)> {
        let mut out = Vec::new();
        r.view(controller, &mut out);
        out.iter().map(|(i, _)| (i.uid.0, i.pos)).collect()
    }

    fn inserted(uid: u32, pos: f32) -> Event {
        Event::Inserted {
            uid: Uid(uid),
            item: ItemId(0),
            count: 1,
            pos,
            side: 0.0,
        }
    }

    #[test]
    fn shadow_compares_at_server_time_and_invalidates_on_gap() {
        let mut copy = Replica::new(TestLines::new());
        copy.monitor_motion();
        let packet = |tick, pos| {
            let Frame::Line(mut s) = snap(0, 0, vec![item(1, pos)]) else {
                unreachable!()
            };
            s.speed = 0.0625;
            proto::encode(tick, &[Frame::Line(s)])
        };
        assert!(copy.apply(&packet(10, 1.)));
        assert!(copy.apply(&packet(26, 2.)));
        assert_eq!(copy.motion_stats().unwrap().compared, 1);
        assert_eq!(copy.motion_stats().unwrap().arrival_samples, 1);
        assert_eq!(copy.motion_stats().unwrap().max_arrival_error, 1.);
        assert_eq!(copy.motion_stats().unwrap().divergent, 0);
        assert!(copy.apply(&packet(42, 3.5)));
        assert_eq!(copy.motion_stats().unwrap().divergent, 1);
        assert!(copy.apply(&proto::encode(
            43,
            &[ev(0, 2, vec![Event::Removed { uid: Uid(1) }])]
        )));
        assert!(copy.apply(&packet(44, 1.)));
        assert_eq!(copy.motion_stats().unwrap().compared, 2);
        copy.forget_column([0, 0]);
        assert!(copy.apply(&packet(48, 1.)));
        assert_eq!(copy.motion_stats().unwrap().compared, 2);
    }

    #[test]
    fn delayed_clients_measure_clock_skew_separately_from_formula_error() {
        for delay in [0, 1, 2, 4, 6] {
            let mut copy = Replica::new(crate::Lines::new());
            copy.monitor_motion();
            for t in 0..=120 {
                if t == 0 || t == 100 + delay {
                    let tick = if t == 0 { 0 } else { 100 };
                    let Frame::Line(mut s) = snap(0, 0, vec![item(1, 1. + tick as f32 / 32.)])
                    else {
                        unreachable!()
                    };
                    s.speed = 1. / 32.;
                    assert!(copy.apply(&proto::encode(tick, &[Frame::Line(s)])));
                }
                copy.tick(&mut HoldAtEnd);
            }
            let stats = copy.motion_stats().unwrap();
            assert_eq!((stats.compared, stats.divergent), (1, 0));
            assert_eq!(stats.max_tick_drift, delay);
            assert_eq!(stats.max_arrival_error, delay as f32 / 32.);
        }
    }

    #[test]
    fn synchronized_views_match_across_latency_without_mutating_local_items() {
        use crate::net::playback;
        for speed in [-0.03125, 0.03125] {
            for delay in [0, 1, 2, 3, 4, 5] {
                let mut copy = Replica::new(crate::Lines::new());
                copy.sync_motion();
                let Frame::Line(mut s) = snap(0, 0, vec![item(1, 3.), item(2, 6.)]) else {
                    unreachable!()
                };
                s.speed = speed;
                assert!(copy.apply(&encode(500, &[Frame::Line(s)])));
                let mut reply = None;
                for local in 1..=40 - delay {
                    copy.tick(&mut HoldAtEnd);
                    if let Some(bytes) = copy.clock_request() {
                        let token = playback::request(&bytes).unwrap();
                        reply = Some((
                            local + delay * 2,
                            playback::response(token, 500 + local + delay * 2),
                        ));
                    }
                    if let Some((due, bytes)) = reply
                        && due == local
                    {
                        assert!(copy.clock_response(&bytes));
                        reply = None;
                    }
                    if local + delay >= 18 {
                        let mut view = Vec::new();
                        copy.display_view([0, 64, 0], &mut view).unwrap();
                        assert_eq!(view.len(), 2);
                        for (i, previous) in view {
                            let initial = if i.uid == Uid(1) { 3. } else { 6. };
                            assert_eq!(i.pos, initial + (local + delay - 1) as f32 * speed);
                            assert_eq!(previous, i.pos - speed);
                        }
                    }
                }
                let mut raw = Vec::new();
                copy.view([0, 64, 0], &mut raw).unwrap();
                let a = raw.iter().find(|(i, _)| i.uid == Uid(1)).unwrap();
                assert_eq!(a.0.pos, 3. + (40 - delay) as f32 * speed);
                // A speed change is a hard boundary; never apply the old formula.
                assert!(copy.apply(&encode(541, &[ev(0, 0, vec![Event::Speed { speed: 0. }])])));
                copy.tick(&mut HoldAtEnd);
                let mut drawn = Vec::new();
                copy.display_view([0, 64, 0], &mut drawn).unwrap();
                copy.view([0, 64, 0], &mut raw).unwrap();
                assert_eq!(raw, drawn);
                assert!(copy.clock_request().is_none());
                copy.reset();
                assert!(!copy.clock_response(&playback::response(1, 800)));
            }
        }
    }

    fn moving(speed: f32, a: f32, b: f32) -> Frame {
        let mut first = item(9, a);
        first.side = -0.45;
        Frame::Line(Snapshot {
            line: line(0),
            seq: 5,
            shape: shape(0),
            speed,
            items: vec![item(4, b), first],
        })
    }

    fn pair(frame: Frame) -> [Replica<crate::Lines>; 2] {
        let mut clients = std::array::from_fn(|_| Replica::new(crate::Lines::new()));
        clients[1].defer_motion();
        for r in &mut clients {
            r.monitor_motion();
            r.sync_motion();
            assert!(r.apply(&encode(0, &[frame.clone()])));
        }
        clients
    }

    fn compare_views([a, b]: &[Replica<crate::Lines>; 2]) {
        let c = shape(0).controller;
        assert_eq!(a.carrying(c), b.carrying(c));
        let (mut left, mut right) = (vec![], vec![]);
        assert_eq!(a.view(c, &mut left), b.view(c, &mut right));
        assert_eq!(left, right);
        assert_eq!(a.display_view(c, &mut left), b.display_view(c, &mut right));
        assert_eq!(left, right);
    }

    #[test]
    fn lazy_views_match_through_stop_and_horizon_in_both_directions() {
        for speed in [0.03125, -0.03125, 0.0625, -0.0625] {
            let mut clients = pair(moving(speed, 3.75, 6.25));
            let k = &clients[1].lines[&line(0)];
            assert_eq!(clients[1].store().items(k.local).count(), 0);
            compare_views(&clients);
            for t in 1..=132 {
                for r in &mut clients {
                    r.tick_display();
                    if let Some(p) = r.clock_request() {
                        let reply = super::super::playback::response(u64::from_le_bytes(p), t + 1);
                        assert!(r.clock_response(&reply));
                    }
                }
                if t > 31 {
                    compare_views(&clients);
                }
            }
            let stats = clients[1].motion_stats().unwrap();
            assert_eq!(stats.materialized, 1);
            assert_eq!(
                stats.skipped_stack_ticks,
                if speed.abs() == 0.03125 { 200 } else { 112 }
            );
        }
    }

    #[test]
    fn lazy_events_resume_at_local_tick_once_even_after_a_gap() {
        for (first, change) in [
            (5, Event::Speed { speed: -0.125 }),
            (
                5,
                Event::Locked {
                    uid: Uid(9),
                    pos: 3.5,
                },
            ),
            (
                5,
                Event::Count {
                    uid: Uid(9),
                    count: 17,
                },
            ),
            (5, Event::Removed { uid: Uid(4) }),
            (5, inserted(22, 6.)),
            (6, Event::Removed { uid: Uid(4) }),
        ] {
            let mut clients = pair(moving(0.03125, 2., 4.));
            let packet = encode(40, &[ev(0, first, vec![change])]);
            for r in &mut clients {
                for _ in 0..17 {
                    r.tick_display();
                }
                assert!(r.apply(&encode(
                    35,
                    &[ev(0, 4, vec![Event::Removed { uid: Uid(9) }])]
                )));
                assert_eq!(r.motion_stats().unwrap().materialized, 0);
                assert!(r.apply(&packet));
                assert!(r.apply(&packet));
                assert_eq!(r.wants().len(), usize::from(first == 6));
            }
            assert_eq!(clients[1].motion_stats().unwrap().materialized, 1);
            compare_views(&clients);
            for _ in 0..12 {
                for r in &mut clients {
                    r.tick_display();
                }
                compare_views(&clients);
            }
        }
    }

    #[test]
    fn lazy_refresh_and_unload_discard_the_old_snapshot_without_replay() {
        let mut clients = pair(moving(0.03125, 2., 4.));
        for r in &mut clients {
            for _ in 0..16 {
                r.tick_display();
            }
            assert!(r.apply(&encode(16, &[moving(0.03125, 2.5, 4.5)])));
            let stats = r.motion_stats().unwrap();
            assert_eq!(stats.arrival_samples, 2);
            assert_eq!(stats.max_arrival_error, 0.);
            assert_eq!(stats.divergent, 0);
            r.forget_column([0, 0]);
            assert!(!r.carrying(shape(0).controller));
            assert_eq!(r.motion_stats().unwrap().materialized, 0);
            assert!(r.apply(&encode(17, &[moving(-0.03125, 3., 5.)])));
            r.tick(&mut HoldAtEnd); // custom world path always restores the store
        }
        assert_eq!(clients[1].motion_stats().unwrap().materialized, 1);
        compare_views(&clients);
    }

    #[test]
    fn lazy_without_clock_never_projects_beyond_insertion_stop() {
        let mut copy = Replica::new(Box::new(crate::Lines::new()) as Box<dyn Store>);
        copy.defer_motion();
        assert!(copy.apply(&encode(40, &[moving(0.125, 2., 9.5)])));
        let anchor = copy.lines[&line(0)].anchor.as_ref().unwrap();
        assert!(anchor.positions(42).is_some());
        assert!(anchor.positions(43).is_none());
        for t in 1..=3 {
            copy.tick_display();
            assert!(copy.clock_request().is_none());
            assert_eq!(copy.lines[&line(0)].deferred.is_some(), t <= 2);
        }
        let mut out = vec![];
        copy.display_view(shape(0).controller, &mut out).unwrap();
        assert_eq!((out[1].0.pos, out[1].1), (9.75, 9.75));
    }

    #[test]
    fn lazy_declines_queue_and_immediate_contact() {
        for frame in [
            moving(0.125, 1., 2.),
            moving(0.125, 2., 9.6875),
            moving(-0.125, 0.125, 4.),
        ] {
            let mut clients = pair(frame);
            assert_eq!(clients[1].motion_stats().unwrap().deferred, 0);
            for r in &mut clients {
                r.tick_display();
            }
            compare_views(&clients);
        }
    }

    #[test]
    fn snapshot_creates_the_line() {
        let mut r = client();
        assert!(r.apply(&encode(
            1,
            &[
                Frame::Key {
                    id: ItemId(0),
                    key: "minecraft:stone".into()
                },
                snap(0, 5, vec![item(7, 1.0), item(8, 3.0)])
            ]
        )));
        assert_eq!(uids(&r, [0, 64, 0]), vec![(7, 1.0), (8, 3.0)]);
        assert_eq!(r.key(ItemId(0)), Some("minecraft:stone"));
        assert!(r.carrying([0, 64, 0]));
        assert!(!r.carrying([16, 64, 0]));
        assert_eq!(r.server_tick, 1);
    }

    #[test]
    fn events_apply_in_order() {
        let mut r = client();
        r.apply(&encode(1, &[snap(0, 0, vec![item(7, 1.0)])]));
        r.apply(&encode(
            2,
            &[ev(
                0,
                0,
                vec![
                    inserted(9, 4.0),
                    Event::Count {
                        uid: Uid(9),
                        count: 5,
                    },
                    Event::Removed { uid: Uid(7) },
                    Event::Locked {
                        uid: Uid(9),
                        pos: 4.5,
                    },
                ],
            )],
        ));
        let mut out = Vec::new();
        r.view([0, 64, 0], &mut out);
        assert_eq!(out.len(), 1);
        assert_eq!(
            (out[0].0.uid, out[0].0.count, out[0].0.pos, out[0].0.locked),
            (Uid(9), 5, 4.5, true)
        );
    }

    #[test]
    fn a_gap_marks_the_line_stale_until_a_snapshot() {
        let mut r = client();
        r.apply(&encode(1, &[snap(0, 0, vec![])]));
        r.apply(&encode(2, &[ev(0, 1, vec![inserted(9, 4.0)])]));
        assert!(r.is_stale(line(0)));
        assert!(uids(&r, [0, 64, 0]).is_empty(), "events after a gap are dropped");
        r.apply(&encode(3, &[ev(0, 2, vec![inserted(10, 4.0)])]));
        assert!(uids(&r, [0, 64, 0]).is_empty());
        assert_eq!(r.wants(), vec![line(0)]);
        assert_eq!(r.wants(), vec![]);
        for _ in 0..ASK_AGAIN_TICKS {
            r.tick(&mut HoldAtEnd);
        }
        assert_eq!(r.wants(), vec![line(0)], "asked again");
        r.apply(&encode(4, &[snap(0, 3, vec![item(10, 4.0)])]));
        assert!(!r.is_stale(line(0)));
        assert_eq!(r.wants(), vec![]);
        r.apply(&encode(5, &[ev(0, 3, vec![Event::Removed { uid: Uid(10) }])]));
        assert!(uids(&r, [0, 64, 0]).is_empty());
    }

    #[test]
    fn events_before_the_snapshot_number_are_skipped() {
        let mut r = client();
        r.apply(&encode(1, &[snap(0, 5, vec![item(7, 1.0)])]));
        // 3 and 4 are in the snapshot; 5 and 6 are new.
        r.apply(&encode(
            1,
            &[ev(
                0,
                3,
                vec![
                    inserted(7, 9.0),
                    Event::Removed { uid: Uid(7) },
                    inserted(8, 2.0),
                    inserted(9, 6.0),
                ],
            )],
        ));
        assert_eq!(uids(&r, [0, 64, 0]), vec![(7, 1.0), (8, 2.0), (9, 6.0)]);
        // Entirely old: nothing.
        r.apply(&encode(1, &[ev(0, 0, vec![Event::Removed { uid: Uid(8) }])]));
        assert_eq!(uids(&r, [0, 64, 0]).len(), 3);
        assert!(!r.is_stale(line(0)));
    }

    #[test]
    fn numbers_wrap() {
        let mut r = client();
        r.apply(&encode(1, &[snap(0, u32::MAX, vec![])]));
        r.apply(&encode(
            2,
            &[ev(0, u32::MAX, vec![inserted(1, 1.0), inserted(2, 3.0)])],
        ));
        r.apply(&encode(3, &[ev(0, 1, vec![inserted(3, 5.0)])]));
        assert!(!r.is_stale(line(0)));
        assert_eq!(uids(&r, [0, 64, 0]).len(), 3);
    }

    #[test]
    fn speed_comes_from_the_event() {
        let mut r = client();
        r.apply(&encode(1, &[snap(0, 0, vec![item(7, 1.0)])]));
        r.tick(&mut HoldAtEnd);
        assert_eq!(uids(&r, [0, 64, 0]), vec![(7, 1.0)], "speed 0 from the snapshot");
        r.apply(&encode(2, &[ev(0, 0, vec![Event::Speed { speed: 0.5 }])]));
        r.tick(&mut HoldAtEnd);
        let mut out = Vec::new();
        r.view([0, 64, 0], &mut out);
        assert_eq!((out[0].0.pos, out[0].1), (1.5, 1.0), "now and a tick ago");
        // At the end it waits for the server.
        for _ in 0..40 {
            r.tick(&mut HoldAtEnd);
        }
        assert_eq!(uids(&r, [0, 64, 0]), vec![(7, 10.0)]);
    }

    #[test]
    fn reset_clears_lines_and_keys() {
        let mut r = client();
        r.apply(&encode(
            1,
            &[
                Frame::Key {
                    id: ItemId(0),
                    key: "a".into(),
                },
                snap(0, 0, vec![item(7, 1.0)]),
                snap(1, 0, vec![]),
            ],
        ));
        r.apply(&encode(2, &[Frame::Reset, snap(1, 4, vec![])]));
        assert_eq!(r.len(), 1);
        assert_eq!(r.key(ItemId(0)), None);
        assert!(r.store().lines().len() == 1, "the store dropped the old lines");
    }

    #[test]
    fn a_new_snapshot_for_the_same_controller_replaces_the_old_line() {
        let mut r = client();
        r.apply(&encode(1, &[snap(0, 0, vec![item(7, 1.0)])]));
        let newer = Frame::Line(Snapshot {
            line: LineId {
                index: 0,
                generation: 1,
            },
            seq: 0,
            shape: shape(0),
            speed: 0.0,
            items: vec![item(9, 2.0)],
        });
        r.apply(&encode(2, &[newer]));
        assert_eq!(r.len(), 1);
        assert_eq!(uids(&r, [0, 64, 0]), vec![(9, 2.0)]);
        assert_eq!(r.store().lines().len(), 1);
        r.apply(&encode(
            3,
            &[Frame::Gone {
                line: LineId {
                    index: 0,
                    generation: 1,
                },
            }],
        ));
        assert!(r.is_empty());
        assert!(r.store().lines().is_empty());
    }

    #[test]
    fn events_of_an_unknown_line_ask_for_it() {
        let mut r = client();
        r.apply(&encode(1, &[ev(3, 0, vec![inserted(1, 1.0)])]));
        assert!(r.is_empty());
        assert_eq!(r.wants(), vec![line(3)]);
        r.apply(&encode(2, &[snap(3, 1, vec![item(1, 1.0)])]));
        for _ in 0..ASK_AGAIN_TICKS {
            r.tick(&mut HoldAtEnd);
        }
        assert_eq!(r.wants(), vec![]);
    }

    #[test]
    fn forget_column_drops_its_lines() {
        let mut r = client();
        r.apply(&encode(1, &[snap(0, 0, vec![]), snap(1, 0, vec![])]));
        r.forget_column([1, 0]);
        assert_eq!(r.len(), 1);
        assert!(r.view([0, 64, 0], &mut Vec::new()).is_some());
        assert!(r.view([16, 64, 0], &mut Vec::new()).is_none());
    }

    #[test]
    fn garbage_changes_nothing() {
        let mut r = client();
        r.apply(&encode(1, &[snap(0, 0, vec![item(7, 1.0)])]));
        let mut bad = encode(2, &[Frame::Reset]);
        bad.push(77);
        assert!(!r.apply(&bad));
        assert_eq!(r.len(), 1);
    }

    /// The server's lines, published to one player, and that player's copy, side by side.
    struct Pair {
        server: TestLines,
        publisher: Publisher,
        dict: Dictionary,
        client: Replica<TestLines>,
        tick: u64,
        bytes: usize,
        events: usize,
    }

    impl Pair {
        fn new() -> Self {
            Pair {
                server: TestLines::new(),
                publisher: Publisher::new(),
                dict: Dictionary::new(),
                client: client(),
                tick: 0,
                bytes: 0,
                events: 0,
            }
        }

        /// `ops` then the server's tick, published; the client takes the messages.
        fn step(&mut self, ops: impl FnOnce(&mut TestLines, &mut Journal)) {
            self.tick += 1;
            let mut j = Journal::default();
            ops(&mut self.server, &mut j);
            self.server.server_tick(&mut j);
            self.events += j
                .records
                .iter()
                .filter(|r| !matches!(r, crate::journal::Record::Moved { .. }))
                .count();
            let (mut parts, _) = self.publisher.parts(&j.records, &self.server);
            parts.extend(self.publisher.safety(self.tick, &self.server));
            let refs: Vec<&_> = parts.iter().collect();
            for m in self
                .dict
                .messages(1, self.tick, false, &refs, &self.server)
            {
                self.bytes += m.len();
                assert!(self.client.apply(&m));
            }
        }

        /// The server's items of `line` and the client's, by server uid.
        fn compare(&self, line: LineId, tolerance: f32) {
            let shape = self.server.shape(line).unwrap();
            let server = self.server.list(line);
            let mut client = Vec::new();
            self.client.view(shape.controller, &mut client);
            let c: Vec<ItemView> = client.into_iter().map(|(i, _)| i).collect();
            assert_eq!(
                server.iter().map(|i| (i.uid, i.count, i.locked)).collect::<Vec<_>>(),
                c.iter().map(|i| (i.uid, i.count, i.locked)).collect::<Vec<_>>(),
                "tick {}",
                self.tick
            );
            for (s, c) in server.iter().zip(&c) {
                assert!(
                    (s.pos - c.pos).abs() <= tolerance,
                    "tick {}: {} vs {}",
                    self.tick,
                    s.pos,
                    c.pos
                );
                assert_eq!(s.side, c.side);
                assert_eq!(
                    self.client.key(c.item),
                    Some(self.server.keys.key(s.item))
                );
            }
        }
    }

    #[test]
    fn client_matches_server_exactly_while_items_flow() {
        let mut p = Pair::new();
        let iron = p.server.keys.intern("minecraft:iron_ingot");
        let gold = p.server.keys.intern("minecraft:gold_ingot");
        let mut l = line(0);
        p.step(|s, j| {
            l = s.create(shape(0), j);
            s.set_speed(l, 0.1, j);
        });
        for t in 0..400u32 {
            p.step(|s, j| {
                if t % 30 == 0 {
                    let it = if t % 60 == 0 { iron } else { gold };
                    s.insert(l, it, 1 + (t % 7) as u8, 0.0, 0.0625, j);
                }
            });
            p.compare(l, 0.0);
            p.client.tick(&mut HoldAtEnd);
        }
        assert!(!p.client.is_stale(l));
    }

    #[test]
    fn client_follows_locks_counts_and_speed_changes() {
        let mut p = Pair::new();
        let iron = p.server.keys.intern("minecraft:iron_ingot");
        let mut l = line(0);
        p.step(|s, j| {
            l = s.create(shape(0), j);
            s.set_speed(l, 0.05, j);
        });
        let mut first = Uid(0);
        for t in 0..400u32 {
            p.step(|s, j| {
                if t % 25 == 0 {
                    let uid = s.insert(l, iron, 4, 0.0, 0.0, j);
                    if t == 0 {
                        first = uid;
                    }
                }
                match t {
                    60 => s.lock(l, first, true, j),
                    90 => s.extract(l, first, 3, j),
                    120 => s.lock(l, first, false, j),
                    150 => s.set_speed(l, 0.0, j),
                    170 => s.set_speed(l, -0.08, j),
                    260 => s.set_speed(l, 0.1, j),
                    _ => {}
                }
            });
            // A speed change reaches the client a tick late: its items are at most that far off.
            p.compare(l, 0.2);
            p.client.tick(&mut HoldAtEnd);
        }
        let per_tick = p.bytes as f64 / p.tick as f64;
        assert!(per_tick < 25.0, "{per_tick} bytes per tick");
        assert!(p.events > 0);
    }

    /// The server on the core's `Lines` throwing items off the end, published to a client whose
    /// copy is `Lines` too: the same items, at the same places except near the end, where the
    /// copy waits for `Removed` 0.25 short of it.
    #[test]
    fn client_on_lines_follows_server_lines() {
        use crate::lines::{Lines, NewItem};
        use crate::net::LinesView;
        use crate::net::double::EjectAtEnd;

        let mut server = Lines::new();
        let mut keys = crate::interner::Interner::new();
        let iron = keys.intern("minecraft:iron_ingot");
        let copper = keys.intern("minecraft:copper_ingot");
        let mut publisher = Publisher::new();
        let mut dict = Dictionary::new();
        let mut client: Replica<Lines> = Replica::new(Lines::new());
        let length = 10u8;
        let line = server.create(LineShape {
            length,
            ..shape(0)
        });
        let mut bytes = 0usize;
        let mut first = None;
        for t in 0..600u32 {
            let mut j = Journal::default();
            if t == 0 {
                server.set_speed(line, 0.1, &mut j);
            }
            if t % 15 == 0 && t < 450 {
                let uid = server.queue_insert(
                    line,
                    NewItem {
                        item: if t % 30 == 0 { iron } else { copper },
                        count: 3,
                        pos: 0.0,
                        side: -0.125,
                        from: None,
                        tag: 0,
                    },
                );
                first.get_or_insert(uid);
            }
            match t {
                100 => server.set_locked(line, first.unwrap(), true, &mut j),
                140 => server.set_locked(line, first.unwrap(), false, &mut j),
                160 => {
                    let second = server.items(line).nth(1).unwrap().uid;
                    server.extract(line, second, 2, &mut j);
                }
                _ => {}
            }
            server.tick(&mut EjectAtEnd, &mut j);
            let view = LinesView::new(&server, &keys);
            let (mut parts, _) = publisher.parts(&j.records, &view);
            parts.extend(publisher.safety(u64::from(t), &view));
            for m in dict.messages(1, u64::from(t), false, &parts.iter().collect::<Vec<_>>(), &view) {
                bytes += m.len();
                assert!(client.apply(&m));
            }
            let s: Vec<ItemView> = server.items(line).collect();
            let mut c = Vec::new();
            client.view([0, 64, 0], &mut c);
            assert_eq!(
                s.iter().map(|i| (i.uid, i.count, i.locked)).collect::<Vec<_>>(),
                c.iter().map(|(i, _)| (i.uid, i.count, i.locked)).collect::<Vec<_>>(),
                "tick {t}"
            );
            for (s, (c, _)) in s.iter().zip(&c) {
                let near_end = s.pos > f32::from(length) - 1.5;
                let off = (s.pos - c.pos).abs();
                assert!(
                    off <= if near_end { 0.25 + 1e-4 } else { 0.0 },
                    "tick {t}: server {} client {}",
                    s.pos,
                    c.pos
                );
                assert_eq!(s.side, c.side);
                assert_eq!(client.key(c.item), Some(keys.key(s.item)));
            }
            client.tick(&mut HoldAtEnd);
        }
        assert!(server.items(line).next().is_none(), "all thrown off");
        assert!(client.view([0, 64, 0], &mut Vec::new()).is_some());
        assert!(!client.carrying([0, 64, 0]));
        assert!(!client.is_stale(line));
        assert!(bytes / 600 < 20, "{} bytes per tick", bytes / 600);
    }
}

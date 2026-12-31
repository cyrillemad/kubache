//! The network's [`View`] and the client copy's [`Store`] over the core's own `Lines`, so the
//! client moves items with the same line tick as the server.

use std::cell::OnceCell;

use rustc_hash::FxHashSet;

use super::replica::Store;
use super::server::View;
use crate::ids::{ItemId, LineId, Pos, Uid};
use crate::interner::Interner;
use crate::journal::Journal;
use crate::lines::{ItemView, LineShape, Lines, NewItem};
use crate::surroundings::Surroundings;

/// The server's lines and the world's keys, as the publisher reads them after the tick.
pub struct LinesView<'a> {
    pub lines: &'a Lines,
    pub keys: &'a Interner,
    /// The live lines, gathered the first time a line neither awake nor carrying is asked about
    /// (`Lines::shape` panics for a line that is gone).
    live: OnceCell<FxHashSet<LineId>>,
}

impl<'a> LinesView<'a> {
    pub fn new(lines: &'a Lines, keys: &'a Interner) -> Self {
        LinesView {
            lines,
            keys,
            live: OnceCell::new(),
        }
    }

    /// Whether `line` is still there. A line the tick just moved is awake or carries items;
    /// only the rest costs a walk over the live lines, once per view.
    fn alive(&self, line: LineId) -> bool {
        self.lines.is_awake(line)
            || self.lines.items(line).next().is_some()
            || self
                .live
                .get_or_init(|| self.lines.live().collect())
                .contains(&line)
    }
}

impl View for LinesView<'_> {
    fn line_at(&self, controller: Pos) -> Option<LineId> {
        self.lines.line_at(controller)
    }
    fn shape(&self, line: LineId) -> Option<LineShape> {
        self.alive(line).then(|| self.lines.shape(line))
    }
    fn speed(&self, line: LineId) -> f32 {
        if self.alive(line) {
            self.lines.speed(line)
        } else {
            0.0
        }
    }
    fn items(&self, line: LineId, out: &mut Vec<ItemView>) {
        out.clear();
        out.extend(self.lines.items(line));
    }
    fn key(&self, item: ItemId) -> &str {
        self.keys.key(item)
    }
}

fn new_item(item: &ItemView) -> NewItem {
    NewItem {
        item: item.item,
        count: item.count,
        pos: item.pos,
        side: item.side,
        from: None,
        tag: 0,
    }
}

/// The client's copy writes no journal: what it would record, the server already said.
impl Store for Lines {
    fn supports_deferred_motion(&self) -> bool {
        true
    }
    fn create(&mut self, shape: LineShape, speed: f32) -> LineId {
        let line = Lines::create(self, shape);
        Lines::set_speed(self, line, speed, &mut Journal::default());
        line
    }
    fn remove(&mut self, line: LineId) {
        Lines::remove(self, line, &mut Journal::default());
    }
    fn set_speed(&mut self, line: LineId, speed: f32) {
        Lines::set_speed(self, line, speed, &mut Journal::default());
    }
    fn place(&mut self, line: LineId, item: &ItemView) -> Uid {
        let uid = item.uid;
        self.place_replica(line, uid, new_item(item));
        if item.locked {
            Lines::set_locked(self, line, uid, true, &mut Journal::default());
        }
        uid
    }
    fn take(&mut self, line: LineId, uid: Uid) {
        Lines::extract(self, line, uid, u8::MAX, &mut Journal::default());
    }
    fn set_count(&mut self, line: LineId, uid: Uid, count: u8) -> Uid {
        let Some(now) = Lines::items(self, line).find(|i| i.uid == uid) else {
            return uid;
        };
        if count < now.count {
            Lines::extract(self, line, uid, now.count - count, &mut Journal::default());
            uid
        } else if count > now.count {
            // The core only ever lowers a count; put it on again with the new one.
            Lines::extract(self, line, uid, u8::MAX, &mut Journal::default());
            Store::place(self, line, &ItemView { count, ..now })
        } else {
            uid
        }
    }
    fn set_lock(&mut self, line: LineId, uid: Uid, locked: bool, pos: f32) -> Uid {
        let Some(now) = Lines::items(self, line).find(|i| i.uid == uid) else {
            return uid;
        };
        if now.pos == pos {
            Lines::set_locked(self, line, uid, locked, &mut Journal::default());
            uid
        } else {
            // The server's word on where it stands: put it on again there.
            Lines::extract(self, line, uid, u8::MAX, &mut Journal::default());
            Store::place(
                self,
                line,
                &ItemView {
                    pos,
                    locked,
                    ..now
                },
            )
        }
    }
    fn items(&self, line: LineId, out: &mut Vec<ItemView>) {
        out.clear();
        out.extend(Lines::items(self, line));
    }
    fn tick(&mut self, world: &mut dyn Surroundings) {
        Lines::tick(self, world, &mut Journal::default());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::{Dir, Slope};
    use crate::net::HoldAtEnd;

    fn shape() -> LineShape {
        LineShape {
            controller: [0, 64, 0],
            length: 8,
            facing: Dir::East,
            slope: Slope::Horizontal,
        }
    }

    fn view(uid: u32, pos: f32) -> ItemView {
        ItemView {
            uid: Uid(uid),
            item: ItemId(1),
            count: 5,
            pos,
            side: 0.25,
            locked: false,
        }
    }

    #[test]
    fn the_view_tells_a_removed_line_from_a_live_one() {
        let mut lines = Lines::new();
        let keys = Interner::new();
        let mut j = Journal::default();
        let a = Lines::create(&mut lines, shape());
        let b = Lines::create(
            &mut lines,
            LineShape {
                controller: [16, 64, 0],
                ..shape()
            },
        );
        Lines::set_speed(&mut lines, b, 0.5, &mut j);
        Lines::remove(&mut lines, a, &mut j);
        let v = LinesView::new(&lines, &keys);
        assert_eq!(v.shape(a), None);
        assert_eq!(v.speed(a), 0.0);
        assert_eq!(v.shape(b).map(|s| s.controller), Some([16, 64, 0]));
        assert_eq!(v.speed(b), 0.5);
        assert_eq!(v.line_at([16, 64, 0]), Some(b));
    }

    #[test]
    fn late_replica_moves_sideways_like_the_server_after_count_and_lock_updates() {
        let mut lines = Lines::new();
        let line = Store::create(&mut lines, shape(), -0.05);
        let mut stack = view(314, 5.0);
        stack.side = 0.675;
        let a = Store::place(&mut lines, line, &stack);
        let a = Store::set_count(&mut lines, line, a, 9);
        let a = Store::set_lock(&mut lines, line, a, true, 4.5);
        Store::tick(&mut lines, &mut HoldAtEnd);
        assert_eq!(lines.items(line).next().unwrap().side, stack.side);
        Store::set_lock(&mut lines, line, a, false, 4.5);
        Store::tick(&mut lines, &mut HoldAtEnd);
        let target = (stack.uid.belt_angle() - 180) as f32 / 1080.0;
        let predicted = lines.items(line).next().unwrap().side;
        assert!((predicted - (stack.side + (target - stack.side) * 0.3)).abs() < 1e-6);
    }

    #[test]
    fn the_store_places_counts_locks_and_moves() {
        let mut lines = Lines::new();
        let line = Store::create(&mut lines, shape(), 0.25);
        let a = Store::place(&mut lines, line, &view(90, 1.0));
        let locked = Store::place(
            &mut lines,
            line,
            &ItemView {
                locked: true,
                ..view(91, 5.0)
            },
        );
        let mut out = Vec::new();
        Store::items(&lines, line, &mut out);
        assert_eq!(out.len(), 2);
        assert!(out[1].locked && !out[0].locked);
        assert_eq!(out[0].side, 0.25);

        assert_eq!(Store::set_count(&mut lines, line, a, 2), a);
        let a = Store::set_count(&mut lines, line, a, 9);
        Store::items(&lines, line, &mut out);
        assert_eq!((out[0].uid, out[0].count, out[0].pos), (a, 9, 1.0));

        // The locked item stays where it is; the other moves.
        Store::tick(&mut lines, &mut HoldAtEnd);
        Store::items(&lines, line, &mut out);
        assert_eq!((out[0].pos, out[1].pos), (1.25, 5.0));

        // Unlocked where the server says.
        let freed = Store::set_lock(&mut lines, line, locked, false, 5.5);
        Store::items(&lines, line, &mut out);
        assert_eq!((out[1].uid, out[1].pos, out[1].locked), (freed, 5.5, false));
        // Locked where it stands: same uid.
        assert_eq!(Store::set_lock(&mut lines, line, freed, true, 5.5), freed);

        // At the end it waits short of the end, never taken off.
        Store::set_lock(&mut lines, line, freed, false, 5.5);
        for _ in 0..100 {
            Store::tick(&mut lines, &mut HoldAtEnd);
        }
        Store::items(&lines, line, &mut out);
        assert_eq!(out.len(), 2);
        assert_eq!(out[1].pos, 8.0 - 0.25);
        assert_eq!(out[0].pos, 8.0 - 1.25);

        Store::take(&mut lines, line, out[1].uid);
        Store::items(&lines, line, &mut out);
        assert_eq!(out.len(), 1);
        Store::remove(&mut lines, line);
        assert!(lines.live().next().is_none());
    }
}

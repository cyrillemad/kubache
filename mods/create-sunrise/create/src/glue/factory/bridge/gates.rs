//! Which belt entrances are taken, for the hand-overs inside the lines' tick.
//!
//! `BeltInventory.canInsertAtFromSide` refuses an item while one put on the same segment from the
//! same side is still in the way. Inside the lines' tick the store can't be read (it is the one
//! ticking), so before each tick it notes here the items still in the way ([`Gates::set`]), and
//! `items::accepts_from_side` asks [`Gates::accepts`]. Only belts that have such an item and are
//! awake are looked at again: on a belt asleep nothing moved.
//!
//! A line refused here waits for the belt that refused it ([`Gates::wait`]) and is woken when
//! that entrance opens: dozing (`DOZE_TICKS`) it would pass on fewer items than Java's.

use create_engine::kinetics::Dir;
use factory::{LineId, Pos};
use std::collections::HashMap;

/// The item last through an entrance (segment, side) that may still be in the way.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Rear {
    segment: i32,
    side: Dir,
    position: f32,
}

/// An entrance asked for: the belt's controller, the segment, the side it is entered from (the
/// way the item goes) and the way the belt moves.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Entrance {
    pub belt: Pos,
    pub segment: i32,
    pub side: Dir,
    pub movement: Dir,
}

#[derive(Default)]
struct Belt {
    positive: bool,
    rear: Vec<Rear>,
}

#[derive(Default)]
pub(crate) struct Gates {
    belts: HashMap<Pos, Belt>,
    /// Lines refused at an entrance, by its belt.
    waiting: HashMap<Pos, Vec<(LineId, Entrance)>>,
    /// Entrances that refused since the last [`Gates::wait`].
    refused: Vec<Entrance>,
}

/// `isBlocking`: whether an item at `position`, put on `segment` from `side`, is in the way of
/// another coming the same way onto a belt that moves toward `movement`.
pub(crate) fn blocks(
    segment: i32,
    side: Dir,
    movement: Dir,
    positive: bool,
    position: f32,
) -> bool {
    let mut at = segment as f32;
    if movement != side {
        at += 0.5;
    } else if !positive {
        at += 1.0;
    }
    if positive {
        position <= at + 1.0
    } else {
        position >= at - 1.0
    }
}

/// Whether an item at `position`, put on `segment`, may be in the way at all, whichever way the
/// belt is entered.
pub(crate) fn may_block(segment: i32, positive: bool, position: f32) -> bool {
    if positive {
        position <= segment as f32 + 1.5
    } else {
        position >= segment as f32 - 0.5
    }
}

impl Gates {
    /// The items of `belt` that may be in the way, as the tick is about to have them: segment, side
    /// and position of each.
    pub fn set(
        &mut self,
        belt: Pos,
        positive: bool,
        items: impl IntoIterator<Item = (i32, Dir, f32)>,
    ) {
        let b = self.belts.entry(belt).or_default();
        b.positive = positive;
        b.rear.clear();
        for (segment, side, position) in items {
            match b
                .rear
                .iter_mut()
                .find(|r| r.segment == segment && r.side == side)
            {
                Some(r) if positive => r.position = r.position.min(position),
                Some(r) => r.position = r.position.max(position),
                None => b.rear.push(Rear {
                    segment,
                    side,
                    position,
                }),
            }
        }
        if b.rear.is_empty() {
            self.belts.remove(&belt);
        }
    }

    fn blocked(&self, e: &Entrance) -> bool {
        self.belts.get(&e.belt).is_some_and(|b| {
            b.rear.iter().any(|r| {
                r.segment == e.segment
                    && r.side == e.side
                    && blocks(r.segment, r.side, e.movement, b.positive, r.position)
            })
        })
    }

    /// Whether nothing the belt held before the tick is in the way at `e`.
    pub fn accepts(&self, e: &Entrance) -> bool {
        !self.blocked(e)
    }

    /// The entrance `e` was refused, for [`Gates::wait`].
    pub fn refuse(&mut self, e: Entrance) {
        self.refused.push(e);
    }

    /// Forgets the refusals so far: the next ones are of the line asking now.
    pub fn asking(&mut self) {
        self.refused.clear();
    }

    /// `line` was refused wherever [`Gates::refuse`] said since [`Gates::asking`]: it waits there.
    pub fn wait(&mut self, line: LineId) {
        for e in self.refused.drain(..) {
            let w = self.waiting.entry(e.belt).or_default();
            if !w.contains(&(line, e)) {
                w.push((line, e));
            }
        }
    }

    /// The lines waiting for an entrance of `belt` that is open now; they wait no more.
    pub fn opened(&mut self, belt: Pos) -> Vec<LineId> {
        let Some(waiting) = self.waiting.remove(&belt) else {
            return Vec::new();
        };
        let (still, open): (Vec<_>, Vec<_>) =
            waiting.into_iter().partition(|(_, e)| self.blocked(e));
        if !still.is_empty() {
            self.waiting.insert(belt, still);
        }
        open.into_iter().map(|(l, _)| l).collect()
    }

    /// `belt` is gone, or lies otherwise.
    pub fn forget(&mut self, belt: Pos) {
        self.belts.remove(&belt);
    }
}

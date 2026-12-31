//! Belt items for the rest of the glue, in both modes (design 4.6, "direct readers"): with a
//! port installed the items of a live belt are in the bridge's store and `Belt::items` is empty;
//! without one they are in `Belt::items`, as before. A reader or writer of a belt's items goes
//! through here and need not know which.
//!
//! The readers take the world, to be called inside a `with_world`. The writers that run game
//! code of their caller (`apply_within`) call `with_world` themselves and must be called outside
//! one. While the store is busy (inside the lines' tick) a reader sees an empty belt and an
//! insert waits for the end of the tick.

use super::{Deferred, busy, defer, read_store, with_store};
use create_engine::belt::{Inventory, Item, Process};
use create_engine::kinetics::Dir;
use create_engine::world::CreateWorld;
use std::borrow::Cow;

fn ported(w: &CreateWorld, dim: usize) -> bool {
    w.has_belt_items_port(dim) && super::has_store(dim)
}

/// The items of the live belt at controller `c` (its `BeltInventory`).
pub fn view(w: &CreateWorld, dim: usize, c: [i32; 3]) -> Option<Cow<'_, Inventory>> {
    let b = w.dims[dim].belts.get(&c)?;
    if ported(w, dim) {
        return read_store(dim, |s| s.export(c)).flatten().map(Cow::Owned);
    }
    Some(Cow::Borrowed(&b.items))
}

/// Whether the live belt at `c` carries any item (`items` not empty).
pub fn has_items(w: &CreateWorld, dim: usize, c: [i32; 3]) -> bool {
    if !w.dims[dim].belts.contains_key(&c) {
        return false;
    }
    if ported(w, dim) {
        return read_store(dim, |s| s.items(c).is_some_and(|i| !i.is_empty())).unwrap_or(false);
    }
    !w.dims[dim].belts[&c].items.items.is_empty()
}

/// `BeltInventory.beltMovementPositive` of the belt at `c`, whose controller turns at `rpm`.
/// Inside the lines' tick the store can't be read: the way `rpm` moves it, as the store
/// would have it unless the belt stands still.
pub fn positive(w: &CreateWorld, dim: usize, c: [i32; 3], rpm: f32) -> bool {
    let Some(b) = w.dims[dim].belts.get(&c) else {
        return false;
    };
    if !ported(w, dim) {
        return b.items.positive;
    }
    read_store(dim, |s| s.positive(c))
        .flatten()
        .unwrap_or_else(|| create_engine::belt::direction_aware_speed(rpm, b.segment.facing) > 0.0)
}

/// `getStackAtOffset` on the belt at `c`.
pub fn stack_at(w: &CreateWorld, dim: usize, c: [i32; 3], offset: i32) -> Option<Item> {
    if ported(w, dim) {
        // In the store, without exporting the belt's items.
        w.dims[dim].belts.get(&c)?;
        return read_store(dim, |s| s.stack_at(c, offset)).flatten();
    }
    view(w, dim, c)?.stack_at(offset).cloned()
}

/// `canInsertAtFromSide` on the belt at `c`; false when there is no such belt.
pub fn can_insert_at_from_side(
    w: &CreateWorld,
    dim: usize,
    c: [i32; 3],
    segment: i32,
    side: Dir,
    movement: Dir,
) -> bool {
    if ported(w, dim) {
        // In the store, without exporting the belt's items.
        return w.dims[dim].belts.contains_key(&c)
            && read_store(dim, |s| {
                s.can_insert_at_from_side(c, segment, side, movement)
            })
            .unwrap_or(false);
    }
    view(w, dim, c).is_some_and(|i| i.can_insert_at_from_side(segment, side, movement))
}

/// `BeltInventory.addItem`: on the belt at `c` from its next tick. Whether the belt is here.
pub fn add(w: &mut CreateWorld, dim: usize, c: [i32; 3], item: Item) -> bool {
    if item.is_empty() || item.removing {
        return false;
    }
    let ported = ported(w, dim);
    let Some(b) = w.dims[dim].belts.get_mut(&c) else {
        return false;
    };
    if !ported {
        b.items.add(item);
        return true;
    }
    if busy(dim) {
        defer(dim, Deferred::Add(c, vec![item]));
    } else {
        with_store(dim, |s| s.add_all(c, vec![item]));
    }
    true
}

/// `canInsertAtFromSide` for a hand-over onto the belt at `c` from `side`. Inside the lines'
/// tick (a belt's end handing to this belt) the store can't be read: what the belt held before
/// the tick is in its [`gates`](super::gates), and the inserts that waited this tick are checked
/// here. A refusal is noted for the line that asked, to be woken when the entrance opens.
pub fn accepts_from_side(
    w: &CreateWorld,
    dim: usize,
    c: [i32; 3],
    segment: i32,
    side: Dir,
    movement: Dir,
) -> bool {
    if !(ported(w, dim) && busy(dim)) {
        return can_insert_at_from_side(w, dim, c, segment, side, movement);
    }
    if !w.dims[dim].belts.contains_key(&c) || movement == side.opposite() {
        return false;
    }
    let entrance = super::gates::Entrance {
        belt: c,
        segment,
        side,
        movement,
    };
    let taken = super::DEFERRED.with_borrow(|d| {
        d.iter().any(|(at, x)| {
            *at == dim
                && matches!(x, Deferred::Add(to, items) if *to == c && items.iter().any(|i| {
                    i.inserted_at == segment && i.inserted_from == Some(side)
                }))
        })
    });
    super::with_gates(dim, |g| {
        let accepts = !taken && g.accepts(&entrance);
        if !accepts {
            g.refuse(entrance);
        }
        accepts
    })
    .unwrap_or(false)
}

/// `BeltPoint.keepAlive`: the first item within .51 of `centre` on the belt at `c` stays still
/// for a tick.
pub fn hold_externally(dim: usize, c: [i32; 3], centre: f32) {
    let ported = crate::glue::world::with_world(|w| ported(w, dim)).unwrap_or(false);
    if ported {
        with_store(dim, |s| s.hold_externally(c, centre));
        return;
    }
    crate::glue::world::with_world(|w| {
        if let Some(b) = w.dims[dim].belts.get_mut(&c)
            && let Some(s) = b
                .items
                .items
                .iter_mut()
                .find(|s| (s.position - centre).abs() < 0.51)
        {
            s.held_externally = true;
        }
    });
}

/// `Inventory::take_within` on the belt at `c`: what was taken off it.
pub fn take_within(
    w: &mut CreateWorld,
    dim: usize,
    c: [i32; 3],
    position: f32,
    max: f32,
) -> Vec<Item> {
    if ported(w, dim) {
        return with_store(dim, |s| s.take_within(c, position, max)).unwrap_or_default();
    }
    w.dims[dim]
        .belts
        .get_mut(&c)
        .map(|b| b.items.take_within(position, max))
        .unwrap_or_default()
}

/// `Inventory::apply_within` on the belt at `c`: whether anything was converted, and whether
/// what a save keeps changed. None when there is no belt there. Calls `with_world` itself; `f`
/// runs outside it.
pub fn apply_within(
    dim: usize,
    c: [i32; 3],
    position: f32,
    max: f32,
    f: &mut dyn FnMut(&mut Item) -> Process,
) -> Option<(bool, bool)> {
    let ported = crate::glue::world::with_world(|w| ported(w, dim)).unwrap_or(false);
    if ported {
        return with_store(dim, |s| s.apply_within(c, position, max, f)).flatten();
    }
    let mut inv = crate::glue::world::with_world(|w| {
        w.dims[dim]
            .belts
            .get_mut(&c)
            .map(|b| std::mem::take(&mut b.items))
    })
    .flatten()?;
    let before = inv.clone();
    let dirty = inv.apply_within(position, max, f);
    let saved_changed = !inv.saved_eq(&before);
    crate::glue::world::with_world(|w| {
        if let Some(b) = w.dims[dim].belts.get_mut(&c) {
            // Items another belt put here meanwhile go after ours.
            let added = std::mem::replace(&mut b.items, inv);
            b.items.add_all(added.transported().items);
        }
    });
    Some((dirty, saved_changed))
}

#[cfg(all(test, feature = "math-shadow"))]
mod transport;

#[cfg(test)]
mod tests {
    use super::super::parity::split_belt_world;
    use super::*;

    const C: [i32; 3] = [15, 8, 0];

    /// The same reads on the split belt without a port and with one.
    #[test]
    fn reads_agree_in_both_modes() {
        let old = split_belt_world();
        let mut new = split_belt_world();
        new.install_belt_items(0, super::super::new_port(0));
        for w in [&old, &new] {
            assert_eq!(view(w, 0, C).unwrap().items.len(), 1);
            assert!(has_items(w, 0, C));
            assert_eq!(stack_at(w, 0, C, 1).unwrap().count, 3);
            assert!(stack_at(w, 0, C, 0).is_none());
            assert!(can_insert_at_from_side(w, 0, C, 0, Dir::Up, Dir::East));
            assert!(view(w, 0, [0, 0, 0]).is_none());
            assert_eq!(positive(w, 0, C, 0.0), old.dims[0].belts[&C].items.positive);
        }
        assert_eq!(view(&old, 0, C), view(&new, 0, C));
    }

    #[test]
    fn reader_sees_nothing_while_the_store_ticks() {
        let mut w = split_belt_world();
        w.install_belt_items(0, super::super::new_port(0));
        with_store(0, |_| {
            assert!(view(&w, 0, C).is_none());
            assert!(!has_items(&w, 0, C));
        });
        assert!(has_items(&w, 0, C));
    }

    #[test]
    fn a_side_insert_waits_while_busy_and_lands_once() {
        let mut w = split_belt_world();
        w.install_belt_items(0, super::super::new_port(0));
        let mut dirt = Item::new("minecraft:dirt", 1, 0, false);
        dirt.inserted_at = 0;
        dirt.inserted_from = Some(Dir::North);
        dirt.position = 0.5;
        with_store(0, |_| {
            assert!(
                (accepts_from_side(&w, 0, C, 0, Dir::North, Dir::East)
                    && add(&mut w, 0, C, dirt.clone()))
            );
            // A second from the same side on the same segment waits for the first.
            assert!(
                !(accepts_from_side(&w, 0, C, 0, Dir::North, Dir::East)
                    && add(&mut w, 0, C, dirt.clone()))
            );
        });
        super::super::flush_deferred(0);
        let dirt_count = view(&w, 0, C)
            .unwrap()
            .to_save()
            .items
            .iter()
            .filter(|i| i.item == "minecraft:dirt")
            .count();
        assert_eq!(dirt_count, 1);
    }

    /// Two belts of three segments in line, `A` handing to `B` (`BeltSide::insert`), as the
    /// lines' tick asks for it. `B` hands to nothing, or throws its items off (`open`).
    struct Two {
        w: CreateWorld,
        open: bool,
        out: usize,
    }

    const A: [i32; 3] = [0, 8, 0];
    const B: [i32; 3] = [0, 8, 3];

    fn handed(item: &Item) -> Item {
        let mut i = item.clone();
        i.position = -create_engine::belt::HANDOFF_EXTRA;
        i.inserted_at = 0;
        i.inserted_from = Some(Dir::South);
        i
    }

    impl super::super::side::OldWorld for Two {
        fn ending(&mut self, c: [i32; 3]) -> create_engine::belt::Ending {
            use create_engine::belt::Ending;
            match (c == A, self.open) {
                (true, _) => Ending::Insert,
                (_, true) => Ending::Eject,
                _ => Ending::Blocked,
            }
        }
        fn insert(&mut self, _: [i32; 3], item: &Item) -> Option<u8> {
            if !accepts_from_side(&self.w, 0, B, 0, Dir::South, Dir::South) {
                return Some(item.count);
            }
            add(&mut self.w, 0, B, handed(item));
            Some(0)
        }
        fn process(&mut self, _: [i32; 3], _: i32, _: &mut Item, _: bool) -> Option<Process> {
            None
        }
        fn tunnel(&mut self, _: [i32; 3], _: i32, _: &mut Item) -> create_engine::belt::TunnelStep {
            create_engine::belt::TunnelStep::Pass
        }
        fn funnel(&mut self, _: [i32; 3], _: i32) -> Option<(create_engine::funnel::OnBelt, Dir)> {
            None
        }
        fn funnel_insert(&mut self, _: [i32; 3], _: i32, item: &Item) -> Option<u8> {
            Some(item.count)
        }
        fn eject(&mut self, _: [i32; 3], _: &Item) {
            self.out += 1;
        }
    }

    const SPEED: f32 = 96.0 / 480.0;

    fn stone() -> Item {
        let mut i = Item::new("minecraft:cobblestone", 1, 0, false);
        i.position = 0.5;
        i.inserted_at = 0;
        i.inserted_from = Some(Dir::Up);
        i
    }

    /// `ticks` of the two belts in the lines, a stone put on `A` whenever it fits: how many are
    /// on `B` and how many left its end.
    fn run_lines(ticks: usize, open: impl Fn(usize) -> bool) -> (usize, usize) {
        let mut w = super::super::parity::long_belt_world(3, 0);
        let b = w.dims[0].belts[&A].clone();
        w.dims[0].belts.insert(B, b);
        w.install_belt_items(0, super::super::new_port(0));
        with_store(0, |s| {
            for c in [A, B] {
                s.set_shape(
                    c,
                    factory::LineShape {
                        controller: c,
                        length: 3,
                        facing: factory::Dir::South,
                        slope: factory::Slope::Horizontal,
                    },
                );
                s.set_speed(c, SPEED);
            }
        });
        let mut two = Two {
            w,
            open: false,
            out: 0,
        };
        for t in 0..ticks {
            two.open = open(t);
            with_store(0, |s| {
                s.wake(B);
                s.tx_insert(A, 0, Dir::South, stone());
                s.tick(&mut two);
            });
            super::super::flush_deferred(0);
        }
        (
            view(&two.w, 0, B).unwrap().transported().items.len(),
            two.out,
        )
    }

    /// The same with the engine's own inventories (`BeltInventory`), `A` ticked before `B`.
    fn run_inventories(ticks: usize, open: impl Fn(usize) -> bool) -> (usize, usize) {
        use create_engine::belt::{Ending, Inventory, Surroundings};
        struct End<'a>(Option<&'a mut Inventory>, bool);
        impl Surroundings for End<'_> {
            fn ending(&mut self) -> Ending {
                match (&self.0, self.1) {
                    (Some(_), _) => Ending::Insert,
                    (_, true) => Ending::Eject,
                    _ => Ending::Blocked,
                }
            }
            fn insert(&mut self, item: &Item) -> Option<u8> {
                let next = self.0.as_mut()?;
                if !next.can_insert_at_from_side(0, Dir::South, Dir::South) {
                    return Some(item.count);
                }
                next.add(handed(item));
                Some(0)
            }
            fn process(&mut self, _: i32, _: &mut Item, _: bool) -> Option<Process> {
                None
            }
        }
        let mut a = Inventory::from_saved(Vec::new(), true);
        let mut b = Inventory::from_saved(Vec::new(), true);
        let mut out = 0;
        for t in 0..ticks {
            if a.can_insert_at_from_side(0, Dir::Up, Dir::South) {
                a.add(stone());
            }
            a.tick(3, SPEED, true, &mut End(Some(&mut b), false));
            out += b
                .tick(3, SPEED, true, &mut End(None, open(t)))
                .ejected
                .len();
        }
        (b.transported().items.len(), out)
    }

    /// The alpha server's pile (24.12): a belt handing to one that can't move on put another
    /// stack at its start every time it had one, 10 766 of them in one spot.
    #[test]
    fn a_full_belt_takes_nothing_from_the_belt_behind() {
        let (old, _) = run_inventories(2000, |_| false);
        assert_eq!(run_lines(2000, |_| false), (old, 0));
    }

    /// A free belt passes on as many as Java's, and one that was full goes on once it empties.
    #[test]
    fn belts_in_line_pass_on_as_many_as_the_inventories() {
        for open in [|_: usize| true, |t: usize| t / 150 % 2 == 1] {
            let (_, old) = run_inventories(3000, open);
            let (_, new) = run_lines(3000, open);
            assert!(old > 100);
            assert!(new.abs_diff(old) * 50 <= old, "{new} against {old}");
        }
    }
}

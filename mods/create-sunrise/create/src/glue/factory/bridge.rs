//! The bridge between the new core and the old path.
//!
//! Owner: front F4 (bridge). What goes here: the `BeltItems` port over the `factory` crate
//! ([`make_port`]), transactional insert and extract, the `Surroundings` callbacks to machines,
//! funnels, tunnels, depots and the belt's end, structures, breaking, the slicer and unloading.
//! Design: `docs/superpowers/specs/2026-12-13-factory-core-design.md`, section 4.6.
//!
//! The signatures here are the contract with the integrator: change them only through it.

use crate::glue::server::ServerLevel;
use create_engine::belt::{Inventory, Item};
use create_engine::belt_items::{BeltItems, Pos};
use std::cell::RefCell;
use std::rc::Rc;

#[cfg(test)]
pub(crate) mod fake_lines;
pub(crate) mod game;
pub(crate) mod gates;
pub mod items;
#[cfg(test)]
pub(crate) mod parity;
pub(crate) mod side;
pub(crate) mod store;

use store::Store;

/// The line store the bridge runs on (its tests too): F1's `Lines`.
pub(crate) type ActiveLines = factory::Lines;

/// Whether the real `Lines` carries belts: with `false`, `make_port` makes no port and the
/// belts keep the old path even with `KUBACHE_FACTORY=new`.
const LINES_READY: bool = true;

/// An insert into a belt that came while its dimension's store was busy (inside the lines'
/// tick, through a callback into the old world): applied right after the tick.
enum Deferred {
    Attach(Pos, Inventory),
    Add(Pos, Vec<Item>),
}

/// A dimension's store, shared with `with_store`'s callers.
type StoreCell = Rc<RefCell<Store<ActiveLines>>>;

thread_local! {
    /// The new core's state of each dimension with a port, by dimension index. The world lives
    /// in a thread-local (`glue::world`), and so does this, beside it.
    static STORES: RefCell<Vec<Option<StoreCell>>> =
        const { RefCell::new(Vec::new()) };
    static DEFERRED: RefCell<Vec<(usize, Deferred)>> = const { RefCell::new(Vec::new()) };
    /// Each store's entrances, readable while it is busy.
    static GATES: RefCell<Vec<Option<store::SharedGates>>> = const { RefCell::new(Vec::new()) };
}

/// Runs `f` on the entrances of `dim`'s store, busy or not. None when `dim` has none.
fn with_gates<R>(dim: usize, f: impl FnOnce(&mut gates::Gates) -> R) -> Option<R> {
    let g = GATES.with_borrow(|g| g.get(dim).cloned().flatten())?;
    let mut g = g.try_borrow_mut().ok()?;
    Some(f(&mut g))
}

fn store_cell(dim: usize) -> Option<StoreCell> {
    STORES.with_borrow(|s| s.get(dim).cloned().flatten())
}

/// Runs `f` on the store of `dim`. None when `dim` has none, or when it is busy (this call came
/// from inside a `with_store` on it: the lines' tick calling back into the old world).
pub(crate) fn with_store<R>(dim: usize, f: impl FnOnce(&mut Store<ActiveLines>) -> R) -> Option<R> {
    let cell = store_cell(dim)?;
    let mut s = cell.try_borrow_mut().ok()?;
    Some(f(&mut s))
}

/// Reads the store of `dim`; None as for [`with_store`].
pub(crate) fn read_store<R>(dim: usize, f: impl FnOnce(&Store<ActiveLines>) -> R) -> Option<R> {
    let cell = store_cell(dim)?;
    let s = cell.try_borrow().ok()?;
    Some(f(&s))
}

/// Whether `dim` has a store (a port is, or is being, installed there).
pub(crate) fn has_store(dim: usize) -> bool {
    store_cell(dim).is_some()
}

/// Whether the store of `dim` is busy (inside its lines' tick).
pub(crate) fn busy(dim: usize) -> bool {
    store_cell(dim).is_some_and(|c| c.try_borrow_mut().is_err())
}

/// Applies the inserts that came while `dim`'s store was busy, in the order they came.
pub(crate) fn flush_deferred(dim: usize) {
    let mine: Vec<Deferred> = DEFERRED.with_borrow_mut(|d| {
        let (mine, rest): (Vec<_>, Vec<_>) = d.drain(..).partition(|(at, _)| *at == dim);
        *d = rest;
        mine.into_iter().map(|(_, x)| x).collect()
    });
    if mine.is_empty() {
        return;
    }
    with_store(dim, |s| {
        for x in mine {
            match x {
                Deferred::Attach(c, items) => s.attach(c, items),
                Deferred::Add(c, items) => s.add_all(c, items),
            }
        }
    });
}

fn defer(dim: usize, x: Deferred) {
    crate::glue::probe::count("factory.deferred", 1);
    DEFERRED.with_borrow_mut(|d| d.push((dim, x)));
}

/// A fresh store for `dim` and the port over it. A store left from an earlier world is dropped.
pub(crate) fn new_port(dim: usize) -> Box<dyn BeltItems> {
    let store = Store::default();
    GATES.with_borrow_mut(|g| {
        if g.len() <= dim {
            g.resize_with(dim + 1, || None);
        }
        g[dim] = Some(store.gates.clone());
    });
    STORES.with_borrow_mut(|s| {
        if s.len() <= dim {
            s.resize_with(dim + 1, || None);
        }
        s[dim] = Some(Rc::new(RefCell::new(store)));
    });
    DEFERRED.with_borrow_mut(|d| d.retain(|(at, _)| *at != dim));
    Box::new(LinesPort { dim })
}

/// Forgets every store (the world closed).
#[allow(dead_code)] // Called by the integrator's world close hook (see the F4 report).
pub(crate) fn forget_all() {
    STORES.with_borrow_mut(Vec::clear);
    GATES.with_borrow_mut(Vec::clear);
    DEFERRED.with_borrow_mut(Vec::clear);
}

/// The port the engine holds: a handle on its dimension's store.
struct LinesPort {
    dim: usize,
}

/// A port call that needs the store while it is busy: nothing the bridge can answer right.
fn busy_read(what: &str) {
    crate::glue::probe::count("factory.busy_read", 1);
    crate::create_log!("[factory] belt port {what} while the lines tick: answered empty");
}

impl BeltItems for LinesPort {
    fn attach(&mut self, controller: Pos, items: Inventory) {
        if with_store(self.dim, |s| s.attach(controller, items.clone())).is_none() {
            defer(self.dim, Deferred::Attach(controller, items));
        }
    }

    fn detach(&mut self, controller: Pos) -> Option<Inventory> {
        match with_store(self.dim, |s| s.detach(controller)) {
            Some(out) => out,
            None => {
                busy_read("detach");
                None
            }
        }
    }

    fn is_empty(&self, controller: Pos) -> bool {
        read_store(self.dim, |s| s.is_empty(controller)).unwrap_or(true)
    }

    fn export(&self, controller: Pos) -> Option<Inventory> {
        match read_store(self.dim, |s| s.export(controller)) {
            Some(out) => out,
            None => {
                busy_read("export");
                None
            }
        }
    }

    fn add_all(&mut self, controller: Pos, items: Vec<Item>) {
        if busy(self.dim) {
            defer(self.dim, Deferred::Add(controller, items));
        } else {
            with_store(self.dim, |s| s.add_all(controller, items));
        }
    }

    fn edit(&mut self, controller: Pos, f: &mut dyn FnMut(&mut Vec<Item>)) -> bool {
        with_store(self.dim, |s| s.edit(controller, f)).unwrap_or(false)
    }

    fn extract_at(
        &mut self,
        controller: Pos,
        index: i32,
        amount: u8,
        simulate: bool,
    ) -> Option<(String, u8)> {
        with_store(self.dim, |s| {
            s.extract_at(controller, index, amount, simulate)
        })
        .flatten()
    }

    fn take_at(&mut self, controller: Pos, index: usize, expected: &Item) -> bool {
        with_store(self.dim, |s| s.take_at(controller, index, expected)).unwrap_or(false)
    }

    fn tx_insert(
        &mut self,
        controller: Pos,
        index: i32,
        movement: create_engine::kinetics::Dir,
        item: Item,
    ) -> bool {
        // Busy: refused, so the inserter keeps its item (nothing is lost, it tries again).
        with_store(self.dim, |s| s.tx_insert(controller, index, movement, item)).unwrap_or(false)
    }

    fn eject_all(&mut self, controller: Pos) -> Vec<Item> {
        with_store(self.dim, |s| s.eject_all(controller)).unwrap_or_default()
    }
}

/// The belt items port for level `lv`, installed by `Factory` at its first level tick with
/// `KUBACHE_FACTORY=new`. None: no port yet, and the level's belts keep the old path.
pub fn make_port(lv: &mut ServerLevel<'_>) -> Option<Box<dyn BeltItems>> {
    if !LINES_READY {
        return None;
    }
    Some(new_port(lv.dim))
}

#[cfg(test)]
mod tests {
    use super::*;
    use create_engine::kinetics::Dir;

    fn item(name: &str, count: u8, position: f32) -> Item {
        let mut i = Item::new(name, count, 30, false);
        i.position = position;
        i
    }

    fn from_side(name: &str, count: u8, segment: i32) -> Item {
        let mut i = item(name, count, segment as f32 + 0.5 + 1.0 / 16.0);
        i.inserted_at = segment;
        i.inserted_from = Some(Dir::Up);
        i
    }

    fn belt() -> Inventory {
        Inventory::from_saved(
            vec![
                item("minecraft:iron_ingot", 3, 1.5),
                item("minecraft:gold_ingot", 5, 0.5),
            ],
            true,
        )
    }

    const C: Pos = [4, 8, 4];

    /// `act` on a port holding `inv` and `old` on `inv` itself (what the engine does without a
    /// port) give the same answer and leave the same thing to save.
    fn same_as_inventory<R: PartialEq + std::fmt::Debug>(
        inv: Inventory,
        act: impl FnOnce(&mut dyn BeltItems) -> R,
        old: impl FnOnce(&mut Inventory) -> R,
    ) {
        let mut port = new_port(7);
        port.attach(C, inv.clone());
        let mut inv = inv;
        assert_eq!(act(&mut *port), old(&mut inv));
        assert_eq!(port.export(C).map(|i| i.to_save()), Some(inv.to_save()));
    }

    #[test]
    fn extract_matches_the_inventory() {
        for (offset, amount, simulate) in
            [(1, 2, false), (1, 3, false), (0, 9, true), (2, 1, false)]
        {
            same_as_inventory(
                belt(),
                |p| p.extract_at(C, offset, amount, simulate),
                |i| i.extract_at(offset, amount, simulate),
            );
        }
    }

    #[test]
    fn take_at_matches_the_inventory() {
        let first = belt().items[0].clone();
        same_as_inventory(
            belt(),
            |p| p.take_at(C, 0, &first),
            |i| {
                i.items.remove(0);
                true
            },
        );
        same_as_inventory(belt(), |p| p.take_at(C, 1, &first), |_| false);
    }

    #[test]
    fn tx_insert_matches_the_inventory() {
        let mut inv = belt();
        inv.add(from_side("minecraft:stone", 1, 0));
        for segment in [0, 1] {
            same_as_inventory(
                inv.clone(),
                |p| {
                    p.tx_insert(
                        C,
                        segment,
                        Dir::East,
                        from_side("minecraft:dirt", 2, segment),
                    )
                },
                |i| {
                    let ok = i.can_insert_at_from_side(segment, Dir::Up, Dir::East);
                    if ok {
                        i.add(from_side("minecraft:dirt", 2, segment));
                    }
                    ok
                },
            );
        }
    }

    #[test]
    fn edit_add_and_eject_match_the_inventory() {
        // The slicer's mirror: the engine keeps the list's order (now against its direction),
        // the store sorts it again. The same items, at the same places.
        let mut port = new_port(9);
        port.attach(C, belt());
        assert!(port.edit(C, &mut |items| {
            for i in items {
                i.position = 2.0 - i.position;
            }
        }));
        let mut want = belt();
        for s in &mut want.items {
            s.position = 2.0 - s.position;
        }
        want.items.reverse();
        assert_eq!(port.export(C), Some(want));
        same_as_inventory(
            belt(),
            |p| {
                p.add_all(C, vec![item("minecraft:dirt", 1, 0.2)]);
                p.is_empty(C)
            },
            |i| {
                i.add_all([item("minecraft:dirt", 1, 0.2)]);
                i.is_empty()
            },
        );
        same_as_inventory(belt(), |p| p.eject_all(C), |i| i.eject_all());
    }

    #[test]
    fn deferred_insert_lands_once_after_the_tick() {
        let mut port = new_port(8);
        port.attach(C, belt());
        let dirt = item("minecraft:dirt", 1, 0.2);
        // Inside the lines' tick the store is busy: the insert waits.
        with_store(8, |_| {
            assert!(busy(8));
            port.add_all(C, vec![dirt.clone()]);
            assert!(!port.tx_insert(C, 0, Dir::East, from_side("minecraft:stone", 1, 0)));
        });
        assert!(!busy(8));
        let count = |port: &dyn BeltItems| {
            port.export(C)
                .unwrap()
                .to_save()
                .items
                .iter()
                .filter(|i| i.item == "minecraft:dirt")
                .count()
        };
        assert_eq!(count(&*port), 0);
        flush_deferred(8);
        assert_eq!(count(&*port), 1);
        flush_deferred(8);
        assert_eq!(count(&*port), 1);
    }
}

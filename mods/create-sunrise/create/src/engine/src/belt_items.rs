//! The port through which the engine reaches the items of a dimension's live belts.
//!
//! Without a port installed ([`CreateWorld::install_belt_items`]) the items of a live belt live
//! in its record (`Belt::items`), as they always have, and every place below runs the code it
//! ran before. With one installed, the items of every live belt (one in `Dimension::belts`) live
//! in the port, and the record's `items` stays empty. Staged (`belt_saved`), hidden
//! (`belt_hidden`) and taken (`take_belt`) inventories stay `Inventory` values in the engine
//! either way: a belt that stops being live hands its items back with [`BeltItems::detach`],
//! and one that becomes live hands them over with [`BeltItems::attach`].
//!
//! [`CreateWorld::install_belt_items`]: crate::world::CreateWorld::install_belt_items

use crate::belt::{Inventory, Item};

pub type Pos = [i32; 3];

/// Where the items of a dimension's live belts live when a port is installed. Without one they
/// are in `Belt::items`, as before. Every method names a belt by its controller.
pub trait BeltItems: Send {
    /// The belt became live (formed, loaded, landed): its items are the port's from now on.
    fn attach(&mut self, controller: Pos, items: Inventory);
    /// The belt stopped being live: its items, handed back.
    fn detach(&mut self, controller: Pos) -> Option<Inventory>;
    /// Whether it has nothing to move or insert (`Inventory::is_empty`).
    fn is_empty(&self, controller: Pos) -> bool;
    /// A copy of its items: for a save, a transaction's image, a reader.
    fn export(&self, controller: Pos) -> Option<Inventory>;
    /// `BeltInventory.addItem` for each: on the belt from its next tick.
    fn add_all(&mut self, controller: Pos, items: Vec<Item>);
    /// Edits the transported items in place (`getTransportedItems`). Whether the belt is here.
    fn edit(&mut self, controller: Pos, f: &mut dyn FnMut(&mut Vec<Item>)) -> bool;
    /// `Inventory::extract_at` on its items.
    fn extract_at(
        &mut self,
        controller: Pos,
        index: i32,
        amount: u8,
        simulate: bool,
    ) -> Option<(String, u8)>;
    /// Removes the item at `index` if it is still `expected`. Whether it did.
    fn take_at(&mut self, controller: Pos, index: usize, expected: &Item) -> bool;
    /// `ItemHandlerBeltSegment.insertItem` from above on segment `index` while
    /// `canInsertAtFromSide` allows. Whether it went in.
    fn tx_insert(
        &mut self,
        controller: Pos,
        index: i32,
        movement: crate::kinetics::Dir,
        item: Item,
    ) -> bool;
    /// `BeltInventory.ejectAll`: every transported item leaves the belt.
    fn eject_all(&mut self, controller: Pos) -> Vec<Item>;
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::world::CreateWorld;
    use crate::world::tests as w;
    use std::collections::HashMap;

    /// A port over the same `Inventory` methods the engine uses without one.
    #[derive(Default)]
    pub(crate) struct MapBeltItems {
        pub live: HashMap<Pos, Inventory>,
    }

    impl BeltItems for MapBeltItems {
        fn attach(&mut self, controller: Pos, items: Inventory) {
            self.live.insert(controller, items);
        }
        fn detach(&mut self, controller: Pos) -> Option<Inventory> {
            self.live.remove(&controller)
        }
        fn is_empty(&self, controller: Pos) -> bool {
            self.live.get(&controller).is_none_or(Inventory::is_empty)
        }
        fn export(&self, controller: Pos) -> Option<Inventory> {
            self.live.get(&controller).cloned()
        }
        fn add_all(&mut self, controller: Pos, items: Vec<Item>) {
            if let Some(i) = self.live.get_mut(&controller) {
                i.add_all(items);
            }
        }
        fn edit(&mut self, controller: Pos, f: &mut dyn FnMut(&mut Vec<Item>)) -> bool {
            match self.live.get_mut(&controller) {
                Some(i) => {
                    f(&mut i.items);
                    true
                }
                None => false,
            }
        }
        fn extract_at(
            &mut self,
            controller: Pos,
            index: i32,
            amount: u8,
            simulate: bool,
        ) -> Option<(String, u8)> {
            self.live
                .get_mut(&controller)?
                .extract_at(index, amount, simulate)
        }
        fn take_at(&mut self, controller: Pos, index: usize, expected: &Item) -> bool {
            let Some(i) = self.live.get_mut(&controller) else {
                return false;
            };
            if i.items.get(index) != Some(expected) {
                return false;
            }
            i.items.remove(index);
            true
        }
        fn tx_insert(
            &mut self,
            controller: Pos,
            index: i32,
            movement: crate::kinetics::Dir,
            item: Item,
        ) -> bool {
            let Some(i) = self.live.get_mut(&controller) else {
                return false;
            };
            if !i.can_insert_at_from_side(index, crate::kinetics::Dir::Up, movement) {
                return false;
            }
            i.add(item);
            true
        }
        fn eject_all(&mut self, controller: Pos) -> Vec<Item> {
            self.live
                .get_mut(&controller)
                .map(Inventory::eject_all)
                .unwrap_or_default()
        }
    }

    type Drop = ([i32; 3], crate::belt::Segment, i32, Item, f32);
    /// The belts' inventories of a column, by block.
    type ColumnBelts = Vec<([i32; 3], Inventory)>;

    /// What the rest of the game sees of a dimension's belt items.
    #[derive(Debug, PartialEq)]
    struct Observed {
        columns: Vec<((i32, i32), ColumnBelts)>,
        drops: Vec<Drop>,
        staged: Vec<([i32; 3], Inventory)>,
    }

    fn observe(world: &CreateWorld) -> Observed {
        let d = &world.dims[0];
        let mut cells: Vec<[i32; 3]> = d.states.keys().copied().collect();
        cells.extend(d.belts.keys().copied());
        cells.extend(d.belt_of.keys().copied());
        cells.sort();
        cells.dedup();
        let mut columns: Vec<(i32, i32)> = cells.iter().map(|p| (p[0] >> 4, p[2] >> 4)).collect();
        columns.sort();
        columns.dedup();
        Observed {
            columns: columns
                .into_iter()
                .map(|(cx, cz)| ((cx, cz), world.column_belts(0, cx, cz)))
                .collect(),
            drops: d.belt_drops.clone(),
            staged: cells
                .iter()
                .filter_map(|c| Some((*c, world.staged_belt_items(0, *c)?.clone())))
                .collect(),
        }
    }

    /// The same `act` on a world without a port and on one with [`MapBeltItems`] installed
    /// before it: the two look the same afterwards.
    fn parity(build: impl Fn() -> CreateWorld, act: impl Fn(&mut CreateWorld)) {
        let mut a = build();
        let mut b = build();
        b.install_belt_items(0, Box::new(MapBeltItems::default()));
        assert!(b.has_belt_items_port(0));
        assert!(!a.has_belt_items_port(0));
        assert_eq!(observe(&a), observe(&b), "before");
        act(&mut a);
        act(&mut b);
        assert_eq!(observe(&a), observe(&b), "after");
    }

    #[test]
    fn parity_unload() {
        for restored in [false, true] {
            parity(
                || w::split_belt_world().0,
                |w| {
                    w.column_unloaded(0, 1, 0);
                    assert!(w.dims[0].belts.is_empty());
                    assert_eq!(w.column_belts(0, 0, 0).len(), 1);
                    w.block_loaded(0, w::SPLIT_END, 11);
                    if restored {
                        w.restore_belt_segment(
                            0,
                            w::SPLIT_END,
                            crate::belt::SavedSegment {
                                controller: w::SPLIT_CONTROLLER,
                                index: 1,
                                length: 2,
                            },
                        );
                    }
                    w::transport_walk(w);
                    assert!(w.dims[0].belts.contains_key(&w::SPLIT_CONTROLLER));
                },
            );
        }
    }

    #[test]
    fn parity_split() {
        parity(
            || {
                let mut w = w::long_belt_world(8, 32.0);
                let mut item = Item::new("minecraft:iron_ingot", 4, 0, false);
                item.position = 5.5;
                w.dims[0].belts.get_mut(&[0, 8, 0]).unwrap().items =
                    Inventory::from_saved(vec![item], true);
                w
            },
            |w| {
                let (middle, start_of_second) = ([0, 8, 3], [0, 8, 4]);
                let (controller, taken) = w.take_belt(0, middle).unwrap();
                assert_eq!(taken.items.items.len(), 1);
                w.switching_block_state(0, middle, w::BELT_END);
                w.block_changed(0, middle, w::BELT_MIDDLE, w::BELT_END);
                w.switching_block_state(0, start_of_second, w::BELT_START);
                w.block_changed(0, start_of_second, w::BELT_MIDDLE, w::BELT_START);
                w.reform_belt(0, controller, taken.items, taken.passengers);
                w.reform_belt(
                    0,
                    start_of_second,
                    Inventory::fresh(Vec::new()),
                    Default::default(),
                );
                w::transport_walk(w);
                assert_eq!(w.belt_chain(0, start_of_second).unwrap().len(), 4);
            },
        );
    }

    #[test]
    fn parity_shorten() {
        parity(
            || {
                let mut w = w::long_belt_world(5, 32.0);
                let mut item = Item::new("minecraft:iron_ingot", 15, 0, false);
                item.position = 0.16249985;
                w.dims[0].belts.get_mut(&[0, 8, 0]).unwrap().items =
                    Inventory::from_saved(vec![item], false);
                w
            },
            |w| {
                let c = [0, 8, 0];
                let (_, mut taken) = w.take_belt(0, c).unwrap();
                w.remove_belt_quietly(0, c);
                w.destroy_belt(0, &mut taken);
                assert!(taken.items.items.is_empty());
                assert_eq!(w.dims[0].belt_drops.len(), 1);
            },
        );
    }

    fn quiet_split_belt() -> CreateWorld {
        w::quiet_split_belt().0
    }

    #[test]
    fn parity_tx_abort() {
        parity(quiet_split_belt, |w| {
            let c = w::SPLIT_CONTROLLER;
            let snapshot = w.tx_snapshot(0, crate::journal::Store::Belt, c);
            assert_eq!(
                w.belt_tx_extract(0, c, 1, 2),
                Some(("minecraft:iron_ingot".to_owned(), 2))
            );
            assert!(w.belt_tx_insert(0, c, 0, w::EAST, w::put_from_above(0, 5)));
            assert!(w.dims[0].belt_changes.is_empty());
            assert!(w.take_belt_saved_changes(0).is_empty());
            w.tx_revert(0, crate::journal::Store::Belt, c, snapshot);
            assert!(w.dims[0].belt_changes.is_empty());
            assert!(w.take_belt_saved_changes(0).is_empty());
            assert!(w.dims[0].tx_committed.is_empty());
        });
    }

    #[test]
    fn parity_tx_save() {
        // A save inside the transaction, then after its commit.
        for commit in [false, true] {
            parity(quiet_split_belt, |w| {
                let c = w::SPLIT_CONTROLLER;
                let snapshot = w.tx_snapshot(0, crate::journal::Store::Belt, c);
                w.belt_tx_extract(0, c, 1, 3);
                assert!(w.belt_tx_insert(0, c, 0, w::EAST, w::put_from_above(0, 5)));
                assert_eq!(w::saved_counts(w), [("minecraft:iron_ingot".to_owned(), 3)]);
                if commit {
                    assert!(w.tx_commit(0, crate::journal::Store::Belt, c, snapshot));
                    assert_eq!(w::saved_counts(w), [("minecraft:gold_ingot".to_owned(), 5)]);
                    assert_eq!(w.dims[0].belt_changes, [c]);
                    assert_eq!(w.take_belt_saved_changes(0), [c].into());
                }
            });
        }
    }

    #[test]
    fn parity_break_in_aborted_tx() {
        parity(quiet_split_belt, |w| {
            let c = w::SPLIT_CONTROLLER;
            let snapshot = w.tx_snapshot(0, crate::journal::Store::Belt, c);
            assert!(w.belt_tx_insert(0, c, 0, w::EAST, w::put_from_above(0, 5)));
            w.belt_tx_extract(0, c, 1, 1);
            w.block_changed(0, w::SPLIT_END, 11, 0);
            assert!(!w.dims[0].belts.contains_key(&c));
            w.tx_revert(0, crate::journal::Store::Belt, c, snapshot);
            assert!(w.dims[0].tx_committed.is_empty());
        });
    }

    #[test]
    fn parity_structure_takes() {
        parity(
            || w::split_belt_world().0,
            |w| {
                w.column_unloaded(0, 1, 0);
                let taken = w.take_staged_belt_items(0, w::SPLIT_CONTROLLER).unwrap();
                assert_eq!(taken.items.len(), 1);
                assert!(w.take_staged_belt_items(0, w::SPLIT_CONTROLLER).is_none());
                // It lands again where it was, with what it carried.
                w.restore_staged_belt(0, w::SPLIT_CONTROLLER, taken, Some(2));
            },
        );
    }

    #[test]
    fn parity_extract() {
        parity(
            || w::split_belt_world().0,
            |w| {
                let c = w::SPLIT_CONTROLLER;
                w.dims[0].belt_changes.clear();
                w.take_belt_saved_changes(0);
                assert_eq!(
                    w.extract_belt_item(0, c, 1, 3, true),
                    Some(("minecraft:iron_ingot".to_owned(), 3))
                );
                assert!(w.dims[0].belt_changes.is_empty());
                assert_eq!(w.extract_belt_item(0, c, 1, 0, false), None);
                assert_eq!(
                    w.extract_belt_item(0, c, 1, 2, false),
                    Some(("minecraft:iron_ingot".to_owned(), 2))
                );
                assert_eq!(w.dims[0].belt_changes, [c]);
                assert_eq!(w.take_belt_saved_changes(0), [c].into());
                assert_eq!(w.busy_belts(0), [c]);
            },
        );
    }

    #[test]
    fn installing_a_port_moves_live_belt_items_into_it() {
        let (mut world, item) = w::split_belt_world();
        let before: HashMap<Pos, Inventory> = world.dims[0]
            .belts
            .iter()
            .map(|(c, b)| (*c, b.items.clone()))
            .collect();
        assert_eq!(before[&w::SPLIT_CONTROLLER].items, [item]);
        let saved = world.column_belts(0, 0, 0);
        world.install_belt_items(0, Box::new(MapBeltItems::default()));
        for b in world.dims[0].belts.values() {
            assert!(b.items.is_empty());
        }
        let port = world.dims[0].belt_port.as_ref().unwrap();
        for (c, items) in &before {
            assert_eq!(port.export(*c).as_ref(), Some(items));
        }
        assert_eq!(world.column_belts(0, 0, 0), saved);
    }

    /// The belt of `loaded_belt_moves_on_its_first_inventory_tick`, saved and loaded back, with
    /// a port installed before it is saved when `port`.
    fn loaded_belt_world(port: bool) -> (CreateWorld, Pos) {
        let mut world = w::item_belt_world(-32.0);
        let c = [0, 8, 0];
        let mut item = Item::new("minecraft:iron_ingot", 16, 180, false);
        item.position = 1.4958333;
        item.inserted_at = 1;
        item.inserted_from = Some(crate::kinetics::Dir::Up);
        world.dims[0].belts.get_mut(&c).unwrap().items.add(item);
        if port {
            world.install_belt_items(0, Box::new(MapBeltItems::default()));
        }
        let members: Vec<_> = (0..5)
            .map(|z| {
                let p = [0, 8, z];
                (
                    p,
                    world.saved_belt_segment(0, p).unwrap(),
                    world.dims[0].kinetics.saved_state(p).unwrap(),
                )
            })
            .collect();
        let inventory = world.column_belts(0, 0, 0);
        world.column_unloaded(0, 0, 0);
        world.load_belt_items(0, inventory.into_iter());
        for (p, saved, kinetic) in members {
            let state = match saved.index {
                0 => 11,
                4 => 13,
                _ => 12,
            };
            world.block_loaded(0, p, state);
            world.restore_belt_segment(0, p, saved);
            assert!(world.dims[0].kinetics.restore_state(p, kinetic));
        }
        (world, c)
    }

    #[test]
    fn no_belt_turn_with_a_port() {
        let (mut world, c) = loaded_belt_world(true);
        let mut turns = world.block_entity_ticks(0, 0);
        let mut belt_turns = 0;
        while let Some(turn) = turns.next(&mut world) {
            if matches!(turn, crate::world::EntityTurn::Belt(_)) {
                belt_turns += 1;
            }
        }
        assert_eq!(belt_turns, 0);
        // The items stayed in the port, untouched.
        assert!(world.dims[0].belts[&c].items.is_empty());
        assert!(!world.dims[0].belt_port.as_ref().unwrap().is_empty(c));
        assert_eq!(world.busy_belts(0), [c]);
        // Without the port the same world gives the controller its turn.
        let (mut world, c) = loaded_belt_world(false);
        assert_eq!(
            world.block_entity_ticks(0, 0).next(&mut world),
            Some(crate::world::EntityTurn::Belt(c))
        );
    }
}

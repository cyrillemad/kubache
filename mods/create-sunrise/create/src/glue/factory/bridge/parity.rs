//! The engine's port parity scenarios (`E/belt_items.rs`, `parity_*`) with the bridge's port in
//! place of the engine's test map: a world without a port and one with `new_port` installed
//! before the same act look the same afterwards. The engine's world helpers are private to its
//! crate, so the worlds are built again here through its public API.

use super::new_port;
use create_engine::belt::{Inventory, Item, SavedSegment};
use create_engine::journal::Store as TxStore;
use create_engine::kinetics::Dir;
use create_engine::world::{CreateWorld, StateTable};

const BELT_START: u32 = 11;
const BELT_MIDDLE: u32 = 12;
const BELT_END: u32 = 13;
const SPLIT_CONTROLLER: [i32; 3] = [15, 8, 0];
const SPLIT_END: [i32; 3] = [16, 8, 0];

pub(crate) fn table(belt_facing: &str, motor: bool) -> CreateWorld {
    let belt = |part| {
        (
            "create:belt",
            vec![
                ("facing", belt_facing),
                ("slope", "horizontal"),
                ("part", part),
            ],
        )
    };
    let mut names = Vec::new();
    if motor {
        names.push(("create:creative_motor", vec![("facing", "east")]));
        names.push(belt("start"));
        names.push(belt("middle"));
        names.push(belt("end"));
        names.push(("create:mechanical_press", vec![("facing", "east")]));
        names.push(("create:shaft", vec![("axis", "x")]));
    } else {
        names.push(belt("start"));
        names.push(belt("end"));
    }
    CreateWorld::new(StateTable::new(
        10,
        names.iter().map(|(n, p)| (*n, p.iter().copied())),
    ))
}

pub(crate) fn transport_walk(w: &mut CreateWorld) {
    let mut turns = w.block_entity_ticks(0, 0);
    while turns.next(w).is_some() {}
}

pub(crate) fn set_motor(w: &mut CreateWorld, pos: [i32; 3], rpm: i32) {
    let s = create_engine::board::Settings {
        row: i32::from(rpm > 0),
        value: rpm.abs(),
    };
    w.board_motor(0, pos, s);
}

/// One belt of `length` segments along +z from `[0, 8, 0]`, its motor at `[-1, 8, 0]`.
pub(crate) fn long_belt_world(length: i32, rpm: i32) -> CreateWorld {
    let mut w = table("south", true);
    for i in 0..length {
        let state = match i {
            0 => BELT_START,
            _ if i == length - 1 => BELT_END,
            _ => BELT_MIDDLE,
        };
        w.apply_block_change(0, [0, 8, i], 0, state, false);
    }
    w.apply_block_change(0, [-1, 8, 0], 0, 10, false);
    set_motor(&mut w, [-1, 8, 0], rpm);
    transport_walk(&mut w);
    w.tick(0, &mut Vec::new());
    w
}

/// A stopped two-segment belt facing east across columns 0 and 1, one item on its end.
pub(crate) fn split_belt_world() -> CreateWorld {
    let mut w = table("east", false);
    w.apply_block_change(0, SPLIT_CONTROLLER, 0, 10, false);
    w.apply_block_change(0, SPLIT_END, 0, 11, false);
    transport_walk(&mut w);
    let mut item = Item::new("minecraft:iron_ingot", 3, 0, false);
    item.position = 1.5;
    w.dims[0].belts.get_mut(&SPLIT_CONTROLLER).unwrap().items =
        Inventory::from_saved(vec![item], false);
    w
}

fn quiet_split_belt() -> CreateWorld {
    let mut w = split_belt_world();
    w.dims[0].belt_changes.clear();
    w.take_belt_saved_changes(0);
    w
}

fn put_from_above(segment: i32, count: u8) -> Item {
    let mut i = Item::new("minecraft:gold_ingot", count, 0, false);
    i.inserted_at = segment;
    i.inserted_from = Some(Dir::Up);
    i.position = segment as f32 + 0.5 + 1.0 / 16.0;
    i
}

fn saved_counts(w: &CreateWorld) -> Vec<(String, u8)> {
    let mut out: Vec<_> = w.column_belts(0, 0, 0)[0]
        .1
        .items
        .iter()
        .map(|i| (i.item.clone(), i.count))
        .collect();
    out.sort();
    out
}

type Drop = ([i32; 3], create_engine::belt::Segment, i32, Item, f32);
/// The belts' inventories of a column, by block.
type ColumnBelts = Vec<([i32; 3], Inventory)>;

#[derive(Debug, PartialEq)]
pub(crate) struct Observed {
    columns: Vec<((i32, i32), ColumnBelts)>,
    drops: Vec<Drop>,
    staged: Vec<([i32; 3], Inventory)>,
}

/// What the rest of the game sees of the belts' items around the scenarios' blocks.
pub(crate) fn observe(w: &CreateWorld) -> Observed {
    let mut columns = Vec::new();
    for cx in -1..=1 {
        for cz in -1..=1 {
            columns.push(((cx, cz), w.column_belts(0, cx, cz)));
        }
    }
    let mut staged = Vec::new();
    for x in -1..=17 {
        for z in -1..=8 {
            let c = [x, 8, z];
            if let Some(i) = w.staged_belt_items(0, c) {
                staged.push((c, i.clone()));
            }
        }
    }
    Observed {
        columns,
        drops: w.dims[0].belt_drops.clone(),
        staged,
    }
}

fn parity(build: impl Fn() -> CreateWorld, act: impl Fn(&mut CreateWorld)) {
    let mut a = build();
    let mut b = build();
    b.install_belt_items(0, new_port(0));
    assert!(b.has_belt_items_port(0));
    for c in b.dims[0].belts.values() {
        assert!(c.items.is_empty(), "the port took the live belts' items");
    }
    assert_eq!(observe(&a), observe(&b), "before");
    act(&mut a);
    act(&mut b);
    assert_eq!(observe(&a), observe(&b), "after");
}

#[test]
fn parity_unload() {
    for restored in [false, true] {
        parity(split_belt_world, |w| {
            w.column_unloaded(0, 1, 0);
            assert!(w.dims[0].belts.is_empty());
            assert_eq!(w.column_belts(0, 0, 0).len(), 1);
            w.block_loaded(0, SPLIT_END, 11);
            if restored {
                w.restore_belt_segment(
                    0,
                    SPLIT_END,
                    SavedSegment {
                        controller: SPLIT_CONTROLLER,
                        index: 1,
                        length: 2,
                    },
                );
            }
            transport_walk(w);
            assert!(w.dims[0].belts.contains_key(&SPLIT_CONTROLLER));
        });
    }
}

#[test]
fn parity_split() {
    parity(
        || {
            let mut w = long_belt_world(8, 32);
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
            w.switching_block_state(0, middle, BELT_END);
            w.apply_block_change(0, middle, BELT_MIDDLE, BELT_END, false);
            w.switching_block_state(0, start_of_second, BELT_START);
            w.apply_block_change(0, start_of_second, BELT_MIDDLE, BELT_START, false);
            w.reform_belt(0, controller, taken.items, taken.passengers);
            w.reform_belt(
                0,
                start_of_second,
                Inventory::fresh(Vec::new()),
                Default::default(),
            );
            transport_walk(w);
            assert_eq!(w.belt_chain(0, start_of_second).unwrap().len(), 4);
        },
    );
}

#[test]
fn parity_shorten() {
    parity(
        || {
            let mut w = long_belt_world(5, 32);
            let mut item = Item::new("minecraft:iron_ingot", 15, 0, false);
            item.position = 0.162_499_85;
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

#[test]
fn parity_tx_abort() {
    parity(quiet_split_belt, |w| {
        let c = SPLIT_CONTROLLER;
        let snapshot = w.tx_snapshot(0, TxStore::Belt, c);
        assert_eq!(
            w.belt_tx_extract(0, c, 1, 2),
            Some(("minecraft:iron_ingot".to_owned(), 2))
        );
        assert!(w.belt_tx_insert(0, c, 0, Dir::East, put_from_above(0, 5)));
        assert!(w.dims[0].belt_changes.is_empty());
        assert!(w.take_belt_saved_changes(0).is_empty());
        w.tx_revert(0, TxStore::Belt, c, snapshot);
        assert!(w.dims[0].belt_changes.is_empty());
        assert!(w.take_belt_saved_changes(0).is_empty());
    });
}

#[test]
fn parity_tx_save() {
    for commit in [false, true] {
        parity(quiet_split_belt, |w| {
            let c = SPLIT_CONTROLLER;
            let snapshot = w.tx_snapshot(0, TxStore::Belt, c);
            w.belt_tx_extract(0, c, 1, 3);
            assert!(w.belt_tx_insert(0, c, 0, Dir::East, put_from_above(0, 5)));
            assert_eq!(saved_counts(w), [("minecraft:iron_ingot".to_owned(), 3)]);
            if commit {
                assert!(w.tx_commit(0, TxStore::Belt, c, snapshot));
                assert_eq!(saved_counts(w), [("minecraft:gold_ingot".to_owned(), 5)]);
                assert_eq!(w.dims[0].belt_changes, [c]);
                assert_eq!(w.take_belt_saved_changes(0), [c].into());
            }
        });
    }
}

#[test]
fn parity_break_in_aborted_tx() {
    parity(quiet_split_belt, |w| {
        let c = SPLIT_CONTROLLER;
        let snapshot = w.tx_snapshot(0, TxStore::Belt, c);
        assert!(w.belt_tx_insert(0, c, 0, Dir::East, put_from_above(0, 5)));
        w.belt_tx_extract(0, c, 1, 1);
        w.apply_block_change(0, SPLIT_END, 11, 0, false);
        assert!(!w.dims[0].belts.contains_key(&c));
        w.tx_revert(0, TxStore::Belt, c, snapshot);
    });
}

#[test]
fn parity_structure_takes() {
    parity(split_belt_world, |w| {
        w.column_unloaded(0, 1, 0);
        let taken = w.take_staged_belt_items(0, SPLIT_CONTROLLER).unwrap();
        assert_eq!(taken.items.len(), 1);
        assert!(w.take_staged_belt_items(0, SPLIT_CONTROLLER).is_none());
        w.restore_staged_belt(0, SPLIT_CONTROLLER, taken, Some(2));
    });
}

#[test]
fn parity_extract() {
    parity(split_belt_world, |w| {
        let c = SPLIT_CONTROLLER;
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
    });
}

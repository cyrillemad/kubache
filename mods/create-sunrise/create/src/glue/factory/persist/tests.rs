use super::*;
use crate::glue::world::{with_test_world, with_world};
use crate::platform::testing::{FakeHost, install_attachment_fixture};
use create_engine::world::{CreateWorld, StateTable};

/// A belt of three segments going up east: the controller in column (0, 0), its end in (1, 0).
const CONTROLLER: [i32; 3] = [14, 8, 0];
const SEGMENTS: [([i32; 3], u32); 3] = [([14, 8, 0], 10), ([15, 9, 0], 11), ([16, 10, 0], 12)];
const HOME: [i32; 2] = [0, 0];

fn belt_world() -> CreateWorld {
    CreateWorld::new(StateTable::new(
        10,
        ["start", "middle", "end"].into_iter().map(|part| {
            (
                "create:belt",
                [("facing", "east"), ("slope", "upward"), ("part", part)].into_iter(),
            )
        }),
    ))
}

/// The segments load and the belt forms (`initBelt` on the first block entity ticks).
fn place(w: &mut CreateWorld) {
    for (p, s) in SEGMENTS {
        w.block_loaded(0, p, s);
    }
    let mut turns = w.block_entity_ticks(0, 0);
    while turns.next(w).is_some() {}
}

fn iron(count: u8, pos: f32) -> Item {
    let mut i = Item::new("minecraft:iron_ingot", count, 0, false);
    i.position = pos;
    i
}

/// A formed belt holding 3 + 5 iron ingots.
fn loaded_world() -> CreateWorld {
    let mut w = belt_world();
    place(&mut w);
    w.read_belt_items(
        0,
        CONTROLLER,
        Inventory::fresh(vec![iron(3, 0.5), iron(5, 1.75)]),
    );
    w
}

fn iron_on_belts() -> u64 {
    with_world(|w| {
        w.column_belts(0, HOME[0], HOME[1])
            .iter()
            .flat_map(|(_, inv)| &inv.items)
            .filter(|i| i.item == "minecraft:iron_ingot")
            .map(|i| u64::from(i.count))
            .sum()
    })
    .unwrap()
}

/// Runs `f` with this thread's `create:belts` key and no marks or claims.
pub(in crate::glue::factory) fn with_key<R>(f: impl FnOnce(&AttachmentKey<ColumnBelts>) -> R) -> R {
    let key = install_attachment_fixture("create", descriptor());
    TEST_KEY.set(Some(key.clone()));
    MARKED.with_borrow_mut(HashSet::clear);
    CLAIMS.with_borrow_mut(HashSet::clear);
    HANDED.with_borrow_mut(HashSet::clear);
    let out = f(&key);
    TEST_KEY.set(None);
    out
}

fn level(host: &mut FakeHost) -> ServerLevel<'_> {
    let level = host.level.level();
    ServerLevel {
        host,
        level,
        dim: 0,
        dimension: "minecraft:overworld",
    }
}

fn cx() -> CodecContext {
    CodecContext::empty()
}

/// What the column's attachment encodes to now, decoded back.
fn saved_now(v: &ColumnBelts) -> Option<Vec<SavedLine>> {
    let c = encode(v, &cx()).unwrap()?;
    match decode(&c, &cx()).unwrap() {
        ColumnBelts::Saved(lines) => Some(lines),
        live => panic!("decoded a handle: {live:?}"),
    }
}

fn live() -> ColumnBelts {
    ColumnBelts::Live {
        dim: 0,
        chunk: HOME,
        disk: None,
    }
}

fn value(key: &AttachmentKey<ColumnBelts>, host: &mut FakeHost) -> Option<ColumnBelts> {
    key.get_existing(host, Holder::Chunk(HOME), |v| v.cloned())
        .unwrap()
}

fn old_inventory_tag(count: i32) -> Compound {
    let inv = Compound::from([
        (
            "items".into(),
            Tag::IntArray(vec![0.5f32.to_bits() as i32, 0, 0, count, 0]),
        ),
        (
            "ids".into(),
            Tag::List(vec![Tag::String("minecraft:iron_ingot".into())]),
        ),
    ]);
    Compound::from([(INVENTORY.into(), Tag::Compound(inv))])
}

#[test]
fn saved_round_trips_through_the_codec() {
    let lines = with_test_world(loaded_world(), || column_lines(0, HOME)).unwrap();
    assert_eq!(lines.len(), 1);
    let c = encode(&ColumnBelts::Saved(lines.clone()), &cx())
        .unwrap()
        .unwrap();
    assert!(matches!(c.get(&FORMAT.into()), Some(Tag::Int(1))));
    assert_eq!(decode(&c, &cx()), Ok(ColumnBelts::Saved(lines)));
    assert_eq!(
        decode(&Compound::new(), &cx()),
        Err(AttachmentError::Decode)
    );
}

#[test]
fn live_encodes_what_the_world_holds_now() {
    with_test_world(loaded_world(), || {
        MARKED.with_borrow_mut(|m| m.insert((0, HOME)));
        let lines = saved_now(&live()).unwrap();
        assert_eq!(lines[0].controller, CONTROLLER);
        assert_eq!(save::totals(&lines).get("minecraft:iron_ingot"), Some(&8));
        assert!(
            !MARKED.with_borrow(|m| m.contains(&(0, HOME))),
            "the save clears the column's mark"
        );
        // An item taken off: the next save says so.
        with_world(|w| w.extract_belt_item(0, CONTROLLER, 0, 2, false));
        let lines = saved_now(&live()).unwrap();
        assert_eq!(save::totals(&lines).get("minecraft:iron_ingot"), Some(&6));
    });
}

#[test]
fn live_without_a_world_keeps_the_disk_form() {
    let lines = with_test_world(loaded_world(), || column_lines(0, HOME)).unwrap();
    let disk: Arc<[u8]> = Arc::from(save::encode(&lines));
    let handle = ColumnBelts::Live {
        dim: 0,
        chunk: HOME,
        disk: Some(disk),
    };
    assert_eq!(saved_now(&handle), Some(lines));
    assert_eq!(encode(&live(), &cx()), Err(AttachmentError::Encode));
}

#[test]
fn an_empty_column_removes_the_attachment() {
    with_test_world(belt_world(), || {
        assert_eq!(encode(&live(), &cx()), Ok(None));
    });
    assert_eq!(encode(&ColumnBelts::Saved(Vec::new()), &cx()), Ok(None));
}

#[test]
fn inventory_round_trips_through_a_saved_line() {
    let mut item = iron(7, 2.25);
    item.side_offset = -0.125;
    item.angle = -45;
    item.locked = true;
    item.inserted_at = 2;
    item.inserted_from = Some(Dir::West);
    item.progress = Some(create_engine::sequenced::Progress {
        id: "create:sequenced_assembly/precision_mechanism".into(),
        step: 3,
    });
    let inv = Inventory::from_saved(vec![item, iron(1, 0.0)], true);
    let line = to_saved(CONTROLLER, &inv);
    assert!(to_inventory(&line).saved_eq(&inv));
    assert_eq!(to_inventory(&line).items[0].progress, inv.items[0].progress);
    assert_eq!(to_saved(CONTROLLER, &to_inventory(&line)), line);
    let empty = Inventory::from_saved(Vec::new(), false);
    assert!(!to_saved(CONTROLLER, &empty).positive);
}

#[test]
fn old_empty_assembly_inputs_disappear_without_losing_real_progress() {
    let mut real = Item::new("create:incomplete_track", 1, 0, false);
    real.position = 1.5;
    real.progress = Some(create_engine::sequenced::Progress {
        id: "create:sequenced_assembly/track".into(),
        step: 1,
    });
    let inv = Inventory::from_saved(vec![real.clone(), real.left_of_one()], true);
    let mut line = to_saved(CONTROLLER, &inv);
    assert_eq!(line.items.len(), 1);
    for (key, count) in [
        ("minecraft:air", 0),
        ("minecraft:air", 1),
        ("create:incomplete_track", 0),
    ] {
        let mut old = line.items[0].clone();
        old.key = key.into();
        old.count = count;
        old.locked = true;
        line.items.push(old);
    }
    let bytes = save::encode(&[line]);
    let restored = to_inventory(&save::decode(&bytes).unwrap()[0]);
    assert_eq!(restored.items.len(), 1);
    assert_eq!(restored.items[0].progress, real.progress);
    assert_eq!(restored.items[0].count, 1);
}

#[test]
fn save_unload_reload_keeps_exact_counts() {
    let lines = with_test_world(loaded_world(), || saved_now(&live())).unwrap();
    with_key(|key| {
        with_test_world(belt_world(), || {
            let mut host = FakeHost::new();
            key.set(&mut host, Holder::Chunk(HOME), ColumnBelts::Saved(lines))
                .unwrap();
            load_with(true, &mut level(&mut host), HOME);
            // The chain is not whole yet: the items wait for it.
            with_world(place);
            assert_eq!(iron_on_belts(), 8);
            let back = column_lines(0, HOME).unwrap();
            assert_eq!(back[0].items[0].pos, 0.5);
            assert_eq!(back[0].items[1].pos, 1.75);
        });
    });
}

#[test]
fn the_attachment_claims_its_controllers() {
    let lines = with_test_world(loaded_world(), || saved_now(&live())).unwrap();
    with_key(|key| {
        with_test_world(belt_world(), || {
            let mut host = FakeHost::new();
            key.set(&mut host, Holder::Chunk(HOME), ColumnBelts::Saved(lines))
                .unwrap();
            let mut lv = level(&mut host);
            load_with(true, &mut lv, HOME);
            // The controller's block entity loads after its column: its stale `Inventory` is
            // not read.
            let stale = old_inventory_tag(64);
            assert!(belt_entity_loaded_with(true, &mut lv, CONTROLLER, &stale));
            // A later read of the same entity (`/data`) is.
            assert!(!belt_entity_loaded_with(true, &mut lv, CONTROLLER, &stale));
            // A segment without `Inventory` claims nothing either way.
            assert!(!belt_entity_loaded_with(
                true,
                &mut lv,
                [15, 9, 0],
                &Compound::new()
            ));
        });
    });
}

#[test]
fn old_inventory_is_read_and_converted_in_new_mode() {
    with_key(|key| {
        with_test_world(belt_world(), || {
            let mut host = FakeHost::new();
            let mut lv = level(&mut host);
            assert!(!belt_entity_loaded_with(
                false,
                &mut lv,
                CONTROLLER,
                &old_inventory_tag(4)
            ));
            assert_eq!(
                value(key, &mut host),
                None,
                "the old core writes no attachment"
            );
            let mut lv = level(&mut host);
            assert!(!belt_entity_loaded_with(
                true,
                &mut lv,
                CONTROLLER,
                &old_inventory_tag(4)
            ));
            assert_eq!(
                value(key, &mut host),
                Some(live()),
                "the new core marks the column"
            );
            assert!(MARKED.with_borrow(|m| m.contains(&(0, HOME))));
        });
    });
}

#[test]
fn old_mode_retires_the_attachment() {
    let lines = with_test_world(loaded_world(), || saved_now(&live())).unwrap();
    with_key(|key| {
        with_test_world(belt_world(), || {
            let mut host = FakeHost::new();
            key.set(&mut host, Holder::Chunk(HOME), ColumnBelts::Saved(lines))
                .unwrap();
            let mut lv = level(&mut host);
            load_with(false, &mut lv, HOME);
            assert!(belt_entity_loaded_with(
                false,
                &mut lv,
                CONTROLLER,
                &old_inventory_tag(64)
            ));
            assert!(!key.has(&mut host, Holder::Chunk(HOME)).unwrap());
            with_world(place);
            assert_eq!(
                iron_on_belts(),
                8,
                "the old core holds what the new one saved"
            );
        });
    });
}

#[test]
fn changed_marks_until_the_save() {
    with_key(|key| {
        with_test_world(loaded_world(), || {
            let mut host = FakeHost::new();
            changed(&mut level(&mut host), CONTROLLER);
            assert_eq!(value(key, &mut host), Some(live()));
            assert!(MARKED.with_borrow(|m| m.contains(&(0, HOME))));
            let lines = saved_now(&value(key, &mut host).unwrap()).unwrap();
            assert_eq!(save::totals(&lines).get("minecraft:iron_ingot"), Some(&8));
            assert!(!MARKED.with_borrow(|m| m.contains(&(0, HOME))));
            changed(&mut level(&mut host), CONTROLLER);
            assert!(MARKED.with_borrow(|m| m.contains(&(0, HOME))));
        });
    });
}

#[test]
fn a_reloaded_column_is_marked_again() {
    let lines = with_test_world(loaded_world(), || saved_now(&live())).unwrap();
    with_key(|key| {
        with_test_world(loaded_world(), || {
            let mut host = FakeHost::new();
            changed(&mut level(&mut host), CONTROLLER);
            // The column unloads after its save and comes back with what disk had.
            key.set(
                &mut host,
                Holder::Chunk(HOME),
                ColumnBelts::Saved(lines.clone()),
            )
            .unwrap();
            changed(&mut level(&mut host), CONTROLLER);
            let disk: Arc<[u8]> = Arc::from(save::encode(&lines));
            assert_eq!(
                value(key, &mut host),
                Some(ColumnBelts::Live {
                    dim: 0,
                    chunk: HOME,
                    disk: Some(disk)
                }),
                "a stale mark does not keep the disk form in place"
            );
            load_with(true, &mut level(&mut host), HOME);
            assert!(!MARKED.with_borrow(|m| m.contains(&(0, HOME))));
        });
    });
}

#[test]
fn a_frozen_belt_saves_with_its_controller_column() {
    let lines = with_test_world(loaded_world(), || {
        // The end's column unloads: the belt is no longer whole, and stands frozen.
        with_world(|w| w.column_unloaded(0, 1, 0));
        saved_now(&live())
    })
    .unwrap();
    assert_eq!(save::totals(&lines).get("minecraft:iron_ingot"), Some(&8));
    with_key(|key| {
        with_test_world(belt_world(), || {
            let mut host = FakeHost::new();
            key.set(&mut host, Holder::Chunk(HOME), ColumnBelts::Saved(lines))
                .unwrap();
            load_with(true, &mut level(&mut host), HOME);
            with_world(place);
            assert_eq!(iron_on_belts(), 8);
        });
    });
}

#[test]
fn journal_changes_mark_their_controllers_columns() {
    let line = LineId {
        index: 0,
        generation: 0,
    };
    let unknown = LineId {
        index: 1,
        generation: 0,
    };
    with_key(|key| {
        with_test_world(loaded_world(), || {
            let mut host = FakeHost::new();
            journal_changed(
                &mut level(&mut host),
                &[Record::Moved { line: unknown }],
                |_| None,
            );
            assert_eq!(value(key, &mut host), None);
            journal_changed(&mut level(&mut host), &[Record::Moved { line }], |l| {
                (l == line).then_some(CONTROLLER)
            });
            assert_eq!(value(key, &mut host), Some(live()));
        });
    });
}

#[test]
fn a_save_before_the_belt_forms_keeps_an_old_inventory() {
    with_key(|key| {
        // The column's blocks are not in the engine yet when the chunk is saved.
        with_test_world(belt_world(), || {
            let mut host = FakeHost::new();
            let mut lv = level(&mut host);
            assert!(!belt_entity_loaded_with(
                true,
                &mut lv,
                CONTROLLER,
                &old_inventory_tag(4)
            ));
            // The logistics `load_entity` reads the old `Inventory` next (H2).
            with_world(|w| w.read_belt_items(0, CONTROLLER, Inventory::fresh(vec![iron(4, 0.5)])));
            let lines = saved_now(&value(key, &mut host).unwrap()).expect("the items are saved");
            assert_eq!(save::totals(&lines).get("minecraft:iron_ingot"), Some(&4));
            // Once the belt forms, the column holds it as any other.
            with_world(place);
            let lines = saved_now(&value(key, &mut host).unwrap()).unwrap();
            assert_eq!(lines.len(), 1);
            assert_eq!(save::totals(&lines).get("minecraft:iron_ingot"), Some(&4));
        });
    });
}

#[test]
fn a_save_before_the_belt_forms_keeps_the_attachment_lines() {
    let lines = with_test_world(loaded_world(), || saved_now(&live())).unwrap();
    with_key(|key| {
        with_test_world(belt_world(), || {
            let mut host = FakeHost::new();
            key.set(&mut host, Holder::Chunk(HOME), ColumnBelts::Saved(lines))
                .unwrap();
            load_with(true, &mut level(&mut host), HOME);
            changed(&mut level(&mut host), CONTROLLER);
            let lines = saved_now(&value(key, &mut host).unwrap()).expect("the items are saved");
            assert_eq!(save::totals(&lines).get("minecraft:iron_ingot"), Some(&8));
        });
    });
}

#[test]
fn a_staged_belt_broken_before_it_forms_is_not_saved() {
    with_key(|key| {
        with_test_world(belt_world(), || {
            let mut host = FakeHost::new();
            let mut lv = level(&mut host);
            belt_entity_loaded_with(true, &mut lv, CONTROLLER, &old_inventory_tag(4));
            with_world(|w| {
                w.read_belt_items(0, CONTROLLER, Inventory::fresh(vec![iron(4, 0.5)]));
                // The engine drops the staged items with the block (`belt_drops`).
                w.block_loaded(0, CONTROLLER, 10);
                w.apply_block_change(0, CONTROLLER, 10, 0, false);
            });
            assert_eq!(saved_now(&value(key, &mut host).unwrap()), None);
        });
    });
}

#[cfg(feature = "math-shadow")]
pub(in crate::glue::factory) fn round_trip_clock(
    line: SavedLine,
    tag: Tag,
) -> (Vec<SavedLine>, Vec<Tag>) {
    read_clocks(&write_clocks(vec![line], vec![tag]).unwrap()).unwrap()
}

#[cfg(feature = "math-shadow")]
pub(in crate::glue::factory) fn write_clocks(
    lines: Vec<SavedLine>,
    tags: Vec<Tag>,
) -> Option<Vec<u8>> {
    let data = encode(&ColumnBelts::Timed(lines, tags), &cx()).ok()??;
    Tag::Compound(data).to_network_bytes().ok()
}

#[cfg(feature = "math-shadow")]
pub(in crate::glue::factory) fn read_clocks(bytes: &[u8]) -> Option<(Vec<SavedLine>, Vec<Tag>)> {
    let (Tag::Compound(data), used) = Tag::from_network_bytes(bytes, None).ok()? else {
        return None;
    };
    if used != bytes.len() {
        return None;
    }
    let ColumnBelts::Timed(lines, tags) = decode(&data, &cx()).ok()? else {
        return None;
    };
    Some((lines, tags))
}

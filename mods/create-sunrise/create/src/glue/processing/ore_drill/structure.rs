//! A 3x3x2 drill has one controller, at the centre of the upper layer.
use crate::glue::server::{ServerLevel, update_all};
use crate::glue::states;
use crate::glue::world::with_world;
use crate::platform::{
    BlockFace, HostBlockStates, ItemPart, PlacementContext, PlacementContextEvent, SupportType,
};
use create_engine::Block::{
    CreateoreexcavationDrillingMachine as Drill, CreateoreexcavationDrillingStructure as Casing,
};
use create_engine::ore_drill::{CONTROLLER, cell_at, supports};

type Pos = [i32; 3];

/// Like LargeWheel, check the whole footprint on both sides before consuming an item.
/// Put the controller directly in its final cell. There is no provisional inventory to move.
pub(crate) struct Placement;

#[crate::platform::sunrise_part]
impl ItemPart for Placement {
    fn placement_context(
        &self,
        side: crate::platform::LevelSide<'_>,
        event: &mut PlacementContextEvent<'_>,
    ) -> Option<Option<PlacementContext>> {
        let (level, _) = states::level_view(side);
        let mut next = event.context.clone();
        let facts = level.block_states();
        let plan = create_engine::ore_drill::placement(
            [next.pos.x, next.pos.y, next.pos.z],
            |p| {
                level
                    .block_state(p)
                    .is_some_and(|s| facts.replaceable(s) == Some(true))
            },
            |p| level.block_face_sturdy(p, BlockFace::Up, SupportType::Full) == Some(true),
        );
        if plan.obstruction.is_some() {
            return Some(None);
        }
        [next.pos.x, next.pos.y, next.pos.z] = plan.pos;
        next.hit_pos = next.pos;
        next.hit[1] += 1.0;
        next.replace_clicked = true;
        next.inside = false;
        Some(Some(next))
    }
}

fn supported(lv: &ServerLevel<'_>, pos: Pos) -> bool {
    supports(pos).all(|p| {
        lv.is_loaded(p)
            && lv
                .level
                .block_face_sturdy(&*lv.host, p, BlockFace::Up, SupportType::Full)
                == Some(true)
    })
}

fn casing(pos: Pos) -> impl Iterator<Item = (u8, Pos)> {
    (0..18)
        .filter(|&i| i != CONTROLLER)
        .map(move |i| (i, cell_at(pos, i)))
}

fn owns(lv: &ServerLevel<'_>, p: Pos, i: u8) -> bool {
    matches!(lv.info(p), Some((Casing, s)) if s.drill_cell == i)
}

/// A newly placed or pre-upgrade machine has no casing yet. A partial casing
/// means a cell was broken. Never repair it over another block.
fn assemble(lv: &mut ServerLevel<'_>, pos: Pos) -> bool {
    let mut existing = 0;
    for (i, p) in casing(pos) {
        if owns(lv, p, i) {
            existing += 1;
        } else if !free(lv, p) {
            return false;
        }
    }
    if existing != 0 {
        return existing == 17;
    }
    for (i, p) in casing(pos) {
        let Some(state) = states::resolve(states::key(Casing), &[("cell", &i.to_string())]) else {
            return false;
        };
        // Earlier writes may have caused neighbour updates.
        if !free(lv, p) || !lv.set_state(p, state, update_all()) {
            return false;
        }
    }
    true
}

fn free(lv: &ServerLevel<'_>, p: Pos) -> bool {
    lv.block_state(p)
        .is_some_and(|s| lv.host.block_states().replaceable(s) == Some(true))
}

fn check(lv: &mut ServerLevel<'_>, pos: Pos) {
    if !lv.is_loaded(pos) || !supports(pos).all(|p| lv.is_loaded(p)) {
        with_world(|w| w.dims[lv.dim].drill_deferred.insert(pos));
        return;
    }
    let controller = |lv: &ServerLevel<'_>| matches!(lv.info(pos), Some((Drill, _)));
    if controller(lv) {
        if supported(lv, pos) && assemble(lv, pos) && controller(lv) {
            return;
        }
        // Only the controller drops the machine and its inventory, through normal removal.
        if controller(lv) && !lv.destroy_block(pos, true) {
            with_world(|w| w.dims[lv.dim].drill_checks.insert(pos));
            return;
        }
    }
    let Some(air) = lv.host.block_state_id("minecraft:air") else {
        return;
    };
    for (i, p) in casing(pos) {
        if owns(lv, p, i) && !lv.set_state(p, air, update_all()) {
            with_world(|w| w.dims[lv.dim].drill_checks.insert(pos));
        }
    }
}

pub(crate) fn tick(lv: &mut ServerLevel<'_>) {
    let checks =
        with_world(|w| std::mem::take(&mut w.dims[lv.dim].drill_checks)).unwrap_or_default();
    for pos in checks {
        check(lv, pos);
    }
}

#[cfg(all(test, feature = "addons"))]
#[test]
fn drill_assembly_and_breakage() {
    use crate::glue::processing::ore_drill::rim_controller;
    use crate::glue::trains::test_server::{AIR, STONE, TestServer, isolated_assembly};
    use crate::glue::world::with_test_world;
    use create_engine::kinetics::Dir;
    const MACHINE: &str = "createoreexcavation:drilling_machine[facing=north]";
    const P: Pos = [15, 64, -16];
    isolated_assembly(
        "glue::processing::ore_drill::structure::drill_assembly_and_breakage",
        || {
            let parts = casing(P).enumerate().map(|(n, (i, _))| {
                let name: &'static str =
                    format!("createoreexcavation:drilling_structure[cell={i}]").leak();
                (name, n as u16)
            });
            let extra = [(MACHINE, 0)].into_iter().chain(parts);
            let (mut s, world) = TestServer::with_extra_states(&[], |_| {}, extra);
            for p in supports(P) {
                s.place(p, STONE);
            }
            let drill = s.state(MACHINE);
            let air = s.state(AIR);
            let stone = s.state(STONE);
            with_test_world(world, || {
                // An existing unframed machine crossing four chunks waits for the last one.
                s.place(P, MACHINE);
                s.unloaded.insert([1, -2]);
                with_world(|w| w.block_loaded(0, P, states::id(drill).unwrap()));
                tick(&mut s.level());
                assert!(s.writes.is_empty() && s.destroyed.is_empty());
                s.unloaded.clear();
                with_world(|w| w.column_loaded(0, 1, -2));
                tick(&mut s.level());
                assert_eq!(s.writes.len(), 17);
                for (i, p) in casing(P) {
                    assert!(owns(&s.level(), p, i));
                }
                assert_eq!(
                    rim_controller(&s.level(), [15, 63, -17], Dir::North, true),
                    Some(P)
                );
                assert_eq!(
                    rim_controller(&s.level(), [15, 64, -15], Dir::South, false),
                    Some(P)
                );
                // Unloading an adjacent column must pause the drill without dropping anything.
                with_world(|w| {
                    w.column_unloaded(0, 1, -2);
                    assert!(w.dims[0].drill_deferred.contains(&P));
                    w.column_loaded(0, 1, -2);
                });
                tick(&mut s.level());
                assert!(s.destroyed.is_empty());
                assert_eq!(s.writes.len(), 17);
                // Removing a corner support wakes the controller once, even with duplicate events.
                let corner = [16, 62, -17];
                s.place(corner, AIR);
                with_world(|w| {
                    w.drill_ground_changed(0, corner);
                    w.drill_ground_changed(0, corner);
                });
                tick(&mut s.level());
                tick(&mut s.level());
                assert_eq!(s.destroyed, [(P, true)]);
                assert!(casing(P).all(|(_, p)| s.level().block_state(p) == Some(air)));
                // Replacing a casing cell breaks this drill but preserves the replacement.
                s.place(corner, STONE);
                assert!(s.level().set_state(P, drill, update_all()));
                tick(&mut s.level());
                let part = cell_at(P, 17);
                assert!(s.level().set_state(part, stone, update_all()));
                tick(&mut s.level());
                assert_eq!(s.destroyed, [(P, true); 2]);
                assert_eq!(s.level().block_state(part), Some(stone));
                // A refused write rolls back any partial casing without dropping extra machines.
                s.place(part, AIR);
                s.refuse.insert(part);
                assert!(s.level().set_state(P, drill, update_all()));
                tick(&mut s.level());
                assert_eq!(s.destroyed, [(P, true); 3]);
                assert!(casing(P).all(|(_, p)| s.level().block_state(p) == Some(air)));
            });
        },
    );
}

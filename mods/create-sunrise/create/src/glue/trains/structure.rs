//! A structure's blocks as a train's or a cart's assembly reads them (`Contraption.moveBlock`'s
//! tests), and blocks turned as they go back (`StructureTransform`).

use super::super::kinetics;
use super::super::server::ServerLevel;
use super::super::world::with_world;
use crate::platform::{BlockState, Host};
use create_engine::contraption::{CHASSIS_RANGE, Chassis, Found, Sticky, radial_side};
use create_engine::kinetics::{Axis, Dir};

fn dir_named(name: &str) -> Option<Dir> {
    Dir::ALL
        .into_iter()
        .find(|d| super::super::kinetics::dir_name(*d) == name)
}

fn axis_named(name: Option<&str>) -> Axis {
    match name {
        Some("x") => Axis::X,
        Some("z") => Axis::Z,
        _ => Axis::Y,
    }
}

/// The block at `p` as a structure search reads it (`contraptions::found`): nothing for air and
/// fluids, skipped where it stands for what else needn't move; unmovable for what Create can't
/// move, and for a block whose block entity is not Create's own (moving a block entity's
/// contents isn't ported: refused rather than emptied); its stickiness, glue (the glue the
/// world keeps), an extended sticker and a chassis.
/// For a train's carriages: carried storage blocks (`cargo`) and sliding doors move too.
pub fn found_carrying(lv: &ServerLevel<'_>, p: [i32; 3]) -> Option<Found> {
    found_with(lv, p, true)
}

fn found_with(lv: &ServerLevel<'_>, p: [i32; 3], storage: bool) -> Option<Found> {
    let state = lv.block_state(p)?;
    let (name, props) = super::state_parts(&*lv.host, state)?;
    let prop = |k: &str| props.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
    let facts = crate::glue::contraptions::facts(lv, p, state);
    let sail =
        name == "create:sail_frame" || (name.starts_with("create:") && name.ends_with("_sail"));
    let sail_facing = sail.then(|| prop("facing").and_then(dir_named)).flatten();
    // A storage block's items ride with it (`MountedStorageManager`, `cargo`). A bogey's own
    // block entity (`StandardBogeyBlockEntity`) is Create's and rides with its carriage.
    let bogey = matches!(name.as_str(), "create:small_bogey" | "create:large_bogey");
    let foreign_entity = !bogey
        && lv.host.block_entity(lv.level, p).is_some_and(|e| {
            e.kind(&*lv.host) != kinetics::kind()
                && !(storage
                    && (crate::glue::contraptions::actors::is_storage_block(&*lv.host, &name, state)
                    // These machines ride as opaque block data, not shared cargo.
                    || (crate::glue::contraptions::actors::portable_machine(&name) && e.data(&*lv.host).is_some())
                    // A sliding door's block entity holds only its animation (`SlidingDoorBlockEntity`).
                    || super::doors::is_sliding_door(&name)))
        });
    let movable = !foreign_entity && create_engine::movement_checks::allowed(&name, &props, &facts);
    let dim = lv.dim;
    let range = with_world(|w| w.dims[dim].chassis_range.get(&p).copied())
        .flatten()
        .unwrap_or(CHASSIS_RANGE);
    let chassis = match name.as_str() {
        // LinearChassisBlock: its kind, axis and glued ends.
        "create:linear_chassis" | "create:secondary_linear_chassis" => Some(Chassis {
            secondary: name == "create:secondary_linear_chassis",
            axis: axis_named(prop("axis")),
            sticky_top: prop("sticky_top") == Some("true"),
            sticky_bottom: prop("sticky_bottom") == Some("true"),
            range,
            radial: None,
        }),
        // RadialChassisBlock: its axis and glued sides.
        "create:radial_chassis" => {
            let axis = axis_named(prop("axis"));
            let sides = Dir::ALL.into_iter().fold(0u8, |acc, d| {
                let glued = radial_side(axis, d).and_then(prop) == Some("true");
                if glued { acc | d.bit() } else { acc }
            });
            Some(Chassis {
                secondary: false,
                axis,
                sticky_top: false,
                sticky_bottom: false,
                range,
                radial: Some(sides),
            })
        }
        _ => None,
    };
    let id = super::car_id(state);
    Some(Found {
        state: id,
        sail_facing,
        sticky: match name.as_str() {
            "minecraft:slime_block" => Some(Sticky::Slime),
            "minecraft:honey_block" => Some(Sticky::Honey),
            _ => None,
        },
        glued: with_world(|w| create_engine::glue::glued_faces(&w.dims[dim].glue, p)).unwrap_or(0),
        sticker: crate::glue::contraptions::sticker_facing(lv, p, &name, &props),
        necessary: create_engine::movement_checks::necessary(&name, &props, &facts),
        movable,
        push_only: facts.push_reaction
            == Some(create_engine::movement_checks::PushReaction::PushOnly),
        chassis,
        attached: create_engine::movement_checks::attached(&name, &props)
            | crate::glue::contraptions::joined_sides(dim, p, &name),
        unsupportive: create_engine::movement_checks::unsupportive(&name, &props, || {
            facts.tags.brittle
        }),
        belt: (name == "create:belt")
            .then(|| crate::glue::contraptions::create_info(id).and_then(|(_, i)| i.belt))
            .flatten(),
    })
}

/// A block state turned `quarter`° about `axis`: `contraptions::turned_state`
/// (`StructureTransform.apply`), on this side's state numbers.
pub fn turned_state(host: &dyn Host, state: BlockState, quarter: i32, axis: Axis) -> BlockState {
    use crate::glue::contraptions;
    contraptions::unnum(contraptions::turned_state(
        host,
        contraptions::num(state),
        quarter,
        axis,
    ))
    .unwrap_or(state)
}

#[cfg(test)]
mod tests {
    use super::super::test_server::TestServer;
    use super::*;
    use crate::glue::{states, world::with_test_world};
    use create_engine::contraption::Refused;
    use create_engine::world::{CreateWorld, StateTable};

    const AIR: &str = "minecraft:air";
    const GRASS: &str = "minecraft:short_grass";
    const TANK: &str = "create:fluid_tank";
    const VAULT: &str = "create:item_vault";

    fn bits(dirs: &[Dir]) -> u8 {
        dirs.iter().fold(0, |acc, d| acc | d.bit())
    }

    fn world() -> CreateWorld {
        CreateWorld::new(StateTable::new(
            states::FIRST,
            std::iter::empty::<(&str, std::iter::Empty<(&str, &str)>)>(),
        ))
    }

    fn attached(server: &mut TestServer, p: [i32; 3]) -> u8 {
        found_carrying(&server.level(), p).unwrap().attached
    }

    const STONE: &str = "minecraft:stone";
    const WHEEL_CELL: &str = "create:water_wheel_structure";

    /// What the two searches (`contraptions::found`, `found_carrying`) read at the block `name`
    /// of destroy speed `speed` and piston push reaction `reaction`: what they found, and
    /// whether it moves.
    fn both_searches(
        name: &'static str,
        speed: f32,
        reaction: crate::platform::PushReaction,
    ) -> (Option<bool>, Option<bool>) {
        let mut s = TestServer::with_states(&[(AIR, 0), (STONE, 1), (name, 2)]);
        s.place([0, 64, 0], name);
        s.destroy_speeds.insert(s.state(name), speed);
        s.push_reactions.insert(s.state(name), reaction);
        let lv = s.level();
        let movable = |f: Option<Found>| f.map(|f| f.movable);
        (
            movable(crate::glue::contraptions::found(&lv, [0, 64, 0])),
            movable(found_carrying(&lv, [0, 64, 0])),
        )
    }

    fn movable_to_both_searches(
        name: &'static str,
        speed: f32,
        reaction: crate::platform::PushReaction,
    ) -> bool {
        both_searches(name, speed, reaction) == (Some(true), Some(true))
    }

    #[test]
    fn disassembly_turns_the_shaft_of_a_downward_deployer() {
        use crate::glue::trains::test_server::{DEPLOYER, isolated_assembly};
        isolated_assembly(
            "glue::trains::structure::tests::disassembly_turns_the_shaft_of_a_downward_deployer",
            || {
                let (s, world) = TestServer::with_carts(&[], |_| {});
                with_test_world(world, || {
                    let start = s.state(DEPLOYER);
                    let across = s.state("create:deployer[axis_along_first=true,facing=down]");
                    for angle in [-90, 90] {
                        assert_eq!(turned_state(&s, start, angle, Axis::Y), across);
                        assert_eq!(turned_state(&s, across, -angle, Axis::Y), start);
                    }
                    assert_eq!(turned_state(&s, start, 180, Axis::Y), start);
                });
            },
        );
    }

    /// `BeltBlock.rotate` (BeltBlock.java:616-631): a vertical belt turned a quarter clockwise (-90°) about Y
    /// goes from facing south (+Z) to west (-Z), so its start and end swap.
    #[test]
    fn a_vertical_belt_on_a_cart_swaps_its_ends_when_its_direction_flips() {
        use crate::glue::trains::test_server::{
            BELT_VERTICAL, BELT_VERTICAL_TURNED, isolated_assembly,
        };
        isolated_assembly(
            "glue::trains::structure::tests::a_vertical_belt_on_a_cart_swaps_its_ends_when_its_direction_flips",
            || {
                let (s, world) = TestServer::with_carts(&[], |_| {});
                with_test_world(world, || {
                    assert_eq!(
                        turned_state(&s, s.state(BELT_VERTICAL), -90, Axis::Y),
                        s.state(BELT_VERTICAL_TURNED)
                    );
                });
            },
        );
    }

    /// A bogey with its block entity (`StandardBogeyBlockEntity`, the type that draws its
    /// wheels) moves, and the train controls glued onto it go with it as one carriage
    /// (`CarriageContraption.assemble`). A bogey held for a foreign block entity was unmovable,
    /// and its carriage gathered nothing (`train_assembly.nothing_attached`).
    #[test]
    fn furnace_requires_readable_data_and_rides_outside_shared_storage() {
        use crate::glue::contraptions::actors;
        use crate::glue::trains::test_server::isolated_assembly;
        use crate::platform::{Compound, Tag};
        isolated_assembly(
            "glue::trains::structure::tests::furnace_requires_readable_data_and_rides_outside_shared_storage",
            || {
                let (mut s, w) = TestServer::with_carts(&[], |r| {
                    r.block_entity_type("minecraft:furnace")
                        .blocks(&["minecraft:furnace"])
                        .build();
                });
                let p = [2, 64, 3];
                s.place(p, "minecraft:furnace");
                s.fake.level.block_entity(p).of_type("minecraft:furnace");
                with_test_world(w, || {
                    assert!(!found_carrying(&s.level(), p).unwrap().movable);
                    let data = Compound::from([("BurnTime".into(), Tag::Int(123))]);
                    s.entity_data.insert(p, data.clone());
                    assert!(found_carrying(&s.level(), p).unwrap().movable);
                    let key = super::super::cargo::key(9, 0);
                    let id = super::super::car_id(s.state("minecraft:furnace"));
                    let (_, failed) =
                        actors::carry_storage(&mut s.level(), key, p, &[([0; 3], id)]);
                    assert!(failed.is_empty());
                    assert!(s.entity_data[&p].is_empty());
                    assert!(actors::carried_storage(0, key).is_none());
                    let saved = actors::storage_to_nbt(&s.level(), key).unwrap();
                    actors::storage_from_nbt(&s.level(), key, Some(&saved));
                    assert_eq!(
                        actors::shown_entities(&s.level(), key)[&[0; 3]].get(&"BurnTime".into()),
                        data.get(&"BurnTime".into())
                    );
                });
            },
        );
    }

    #[test]
    fn a_bogey_with_its_block_entity_carries_what_is_glued_onto_it() {
        use crate::glue::trains::test_server::{BOGEY_X, TRAIN_CONTROLS_EAST, isolated_assembly};
        isolated_assembly(
            "glue::trains::structure::tests::a_bogey_with_its_block_entity_carries_what_is_glued_onto_it",
            || {
                let (mut s, _) = TestServer::with_carts(&[], |r| {
                    r.block_entity_type(super::super::bogey_draw::TYPE)
                        .blocks(&["create:small_bogey"])
                        .build();
                });
                let (bogey, cab) = ([0, 65, 0], [0, 66, 0]);
                s.place(bogey, BOGEY_X);
                s.fake
                    .level
                    .block_entity(bogey)
                    .of_type(super::super::bogey_draw::TYPE);
                s.place(cab, TRAIN_CONTROLS_EAST);
                let mut gather = |glued: bool| {
                    let mut w = world();
                    if glued {
                        w.dims[0]
                            .glue
                            .push(create_engine::glue::Glue::span(bogey, cab));
                    }
                    with_test_world(w, || {
                        let lv = s.level();
                        assert!(lv.host.block_entity(lv.level, bogey).is_some());
                        assert!(found_carrying(&lv, bogey).unwrap().movable);
                        create_engine::trains::gather_carriage(bogey, &[], |p| {
                            found_carrying(&lv, p)
                        })
                        .unwrap()
                        .len()
                    })
                };
                assert_eq!(gather(true), 2, "glued: the bogey and the controls");
                // `AbstractBogeyBlock.getStickySurfaces`: only the ends of its axis hold on.
                assert_eq!(gather(false), 1, "unglued: the bogey alone");
            },
        );
    }

    #[test]
    fn the_water_wheel_structure_is_unmovable_to_every_search() {
        // `WaterWheelStructuralBlock.getPistonPushReaction`: `BLOCK`.
        assert!(!movable_to_both_searches(
            WHEEL_CELL,
            2.0,
            crate::platform::PushReaction::Immoveable
        ));
    }

    #[test]
    fn an_ordinary_block_is_movable_to_every_search() {
        assert!(movable_to_both_searches(
            STONE,
            1.5,
            crate::platform::PushReaction::PushPull
        ));
    }

    #[test]
    fn a_block_that_cannot_be_broken_is_unmovable_to_every_search() {
        // `isMovementAllowedFallback`: `getDestroySpeed == -1`.
        for name in [
            "minecraft:light",
            "minecraft:barrier",
            "minecraft:bedrock",
            "minecraft:end_portal_frame",
        ] {
            assert_eq!(
                both_searches(name, -1.0, crate::platform::PushReaction::PushPull),
                (Some(false), Some(false)),
                "{name}"
            );
            assert_eq!(
                both_searches(name, 0.0, crate::platform::PushReaction::PushPull),
                (Some(true), Some(true)),
                "{name}: breakable after all"
            );
        }
    }

    #[test]
    fn a_block_with_nothing_to_move_stays_unless_it_is_brittle() {
        // `isMovementNecessaryFallback`: a block with no collision shape needn't move; a brittle
        // one goes whatever its shape.
        const TORCH: &str = "minecraft:torch";
        let mut s = TestServer::with_states(&[(AIR, 0), (STONE, 1), (GRASS, 2), (TORCH, 3)]);
        s.place([0, 64, 0], GRASS);
        s.place([0, 64, 1], TORCH);
        let (grass, torch) = (s.state(GRASS), s.state(TORCH));
        {
            let lv = s.level();
            assert_eq!(
                both_cells(&lv, [0, 64, 0], [0, 64, 1]),
                (Some(true), Some(true)),
                "solid, both need moving"
            );
        }
        s.hollow.insert(grass);
        s.hollow.insert(torch);
        let lv = s.level();
        assert_eq!(
            both_cells(&lv, [0, 64, 0], [0, 64, 1]),
            (Some(false), Some(true)),
            "hollow: the grass needn't move, the torch does"
        );
    }

    #[test]
    fn a_piston_pushing_into_an_unbreakable_block_fails_even_when_nothing_would_move() {
        // `Contraption.moveBlock` asks `isMovementAllowed` of the block ahead before anything
        // else of it: a light block (`getDestroySpeed == -1`, no collision shape) ahead refuses
        // the move; a block a piston can push through doesn't.
        const LIGHT: &str = "minecraft:light";
        let mut s = TestServer::with_states(&[(AIR, 0), (STONE, 1), (LIGHT, 2), (GRASS, 3)]);
        for x in [0, 2] {
            s.place([x, 64, 0], STONE);
        }
        for (x, name, speed) in [(1, LIGHT, -1.0), (3, GRASS, 0.0)] {
            s.place([x, 64, 0], name);
            s.hollow.insert(s.state(name));
            s.destroy_speeds.insert(s.state(name), speed);
        }
        let stone = crate::glue::contraptions::num(s.state(STONE));
        let lv = s.level();
        let gather = |start: [i32; 3]| {
            create_engine::piston::gather_piston(start, Dir::East, false, false, &[], |p| {
                crate::glue::contraptions::found(&lv, p)
            })
        };
        assert_eq!(gather([0, 64, 0]), Err(Refused::Unmovable([1, 64, 0])));
        assert_eq!(gather([2, 64, 0]), Ok(vec![([0, 0, 0], stone)]));
    }

    /// What the contraptions' search reads at `a` and at `b`: whether each needs moving.
    fn both_cells(lv: &ServerLevel<'_>, a: [i32; 3], b: [i32; 3]) -> (Option<bool>, Option<bool>) {
        (
            crate::glue::contraptions::found(lv, a).map(|f| f.necessary),
            crate::glue::contraptions::found(lv, b).map(|f| f.necessary),
        )
    }

    #[test]
    fn a_formed_fluid_tank_is_attached_to_its_own_blocks_only() {
        let mut s = TestServer::with_states(&[(AIR, 0), (TANK, 1)]);
        let mut world = world();
        let square = [[0, 64, 0], [1, 64, 0], [0, 64, 1], [1, 64, 1]];
        for p in square {
            world.dims[0].tanks.place(p);
            world.dims[0].tanks.tick(p);
        }
        for p in square.into_iter().chain([[5, 64, 0]]) {
            s.place(p, TANK);
        }
        world.dims[0].tanks.place([5, 64, 0]);
        assert_eq!(world.dims[0].tanks.get([1, 64, 1]).unwrap().1.width, 2);

        with_test_world(world, || {
            assert_eq!(attached(&mut s, [0, 64, 0]), bits(&[Dir::East, Dir::South]));
            assert_eq!(attached(&mut s, [1, 64, 1]), bits(&[Dir::West, Dir::North]));
            assert_eq!(attached(&mut s, [5, 64, 0]), 0);
        });
    }

    #[test]
    fn a_formed_item_vault_is_attached_to_its_own_blocks_only() {
        let mut s = TestServer::with_states(&[(AIR, 0), (VAULT, 1)]);
        let mut world = world();
        let mut blocks = Vec::new();
        for y in 0..3 {
            for x in 0..2 {
                for z in 0..2 {
                    blocks.push(create_engine::vault::offset([0, 64, 0], Axis::Z, y, x, z));
                }
            }
        }
        for &p in &blocks {
            world.dims[0].vaults.placed(p, Axis::Z, false);
            world.dims[0].vaults.tick();
            s.place(p, VAULT);
        }
        world.dims[0].vaults.placed([5, 64, 0], Axis::Z, false);
        s.place([5, 64, 0], VAULT);
        assert_eq!(
            world.dims[0].vaults.controller_of([1, 65, 2]),
            Some([0, 64, 0])
        );

        with_test_world(world, || {
            assert_eq!(
                attached(&mut s, [0, 64, 0]),
                bits(&[Dir::East, Dir::Up, Dir::South])
            );
            assert_eq!(
                attached(&mut s, [1, 65, 1]),
                bits(&[Dir::West, Dir::Down, Dir::North, Dir::South])
            );
            assert_eq!(attached(&mut s, [5, 64, 0]), 0);
        });
    }
}

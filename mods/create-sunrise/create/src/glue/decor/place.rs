//! Create's placement of its decorative blocks: `getStateForPlacement` where the placement
//! context is enough (desk bell, item hatch, cardboard, nozzle), and what follows a placement
//! from an item where the template's own placement runs first (placards and clipboards turned,
//! a clipboard keeping its pages, girders joining their neighbours, a large water wheel's room,
//! a peculiar bell looking under itself).

use super::super::persist;
use super::super::server::ServerLevel;
use super::super::states;
use super::{block_of, dir, flag, girders, prop, with, with_props};
use crate::platform::{
    BlockFace, BlockState, ItemPart, LevelHost, OnBlockPlacedByEvent, PlacementContext,
    PlacementContextEvent, Registrar, ServerHost, StateForPlacementEvent,
};
use create_engine::Block;
use create_engine::decor;
use create_engine::kinetics::{Axis, Dir};

pub(super) fn register(r: &mut dyn Registrar) {
    for block in [Block::FactoryGauge, Block::Placard] {
        r.block_part(states::key(block), LenientSupport);
    }
    for block in [
        Block::DeskBell,
        Block::ItemHatch,
        Block::CardboardBlock,
        Block::BoundCardboardBlock,
        Block::Nozzle,
    ] {
        r.block_part(states::key(block), Placement);
    }
    let wheel = r.item_key("create:large_water_wheel");
    r.item_part(wheel, LargeWheel);
    for block in [
        Block::Placard,
        Block::Clipboard,
        Block::MetalGirder,
        Block::PeculiarBell,
    ] {
        let item = r.item_key(block.id());
        r.item_part(item, Placed);
    }
}

fn axis_name(a: Axis) -> &'static str {
    match a {
        Axis::X => "x",
        Axis::Y => "y",
        Axis::Z => "z",
    }
}

fn props_on(
    level: &dyn LevelHost,
    state: BlockState,
    props: &[(&str, &str)],
) -> Option<BlockState> {
    props
        .iter()
        .try_fold(state, |s, (k, v)| level.state_with_property(s, k, v))
}

struct Placement;

#[crate::platform::sunrise_part]
impl crate::platform::BlockPart for Placement {
    fn state_for_placement(
        &self,
        level: crate::platform::LevelSide<'_>,
        event: &mut StateForPlacementEvent<'_>,
    ) -> Option<Option<BlockState>> {
        let (level, _) = states::level_view(level);
        let block = states::level_block(level, event.state)?;
        let c = event.context;
        let clicked = dir(c.face);
        let state = event.state;
        let placed = match block {
            // `DeskBellBlock.getStateForPlacement`: facing the clicked face.
            Block::DeskBell => props_on(
                level,
                state,
                &[("facing", super::super::kinetics::dir_name(clicked))],
            ),
            // `ItemHatchBlock.getStateForPlacement`: only on a side, facing into it.
            Block::ItemHatch => {
                if clicked.axis() == Axis::Y {
                    return Some(None);
                }
                props_on(
                    level,
                    state,
                    &[
                        (
                            "facing",
                            super::super::kinetics::dir_name(clicked.opposite()),
                        ),
                        ("open", "false"),
                    ],
                )
            }
            // `CardboardBlock.getStateForPlacement`: the player's horizontal axis.
            Block::CardboardBlock | Block::BoundCardboardBlock => {
                let (yaw, _, _) = states::placement_view(c.source);
                let axis = decor::horizontal_facing(yaw).axis();
                props_on(level, state, &[("axis", axis_name(axis))])
            }
            // `NozzleBlock.getStateForPlacement`: facing the clicked face; `canSurvive`: only on
            // the front of an encased fan facing the same way.
            Block::Nozzle => {
                let o = clicked.offset();
                let p = [c.pos.x - o[0], c.pos.y - o[1], c.pos.z - o[2]];
                let behind = level
                    .block_state(p)
                    .and_then(|state| states::level_info(level, state))
                    .filter(|(b, _)| *b == Block::EncasedFan)
                    .and_then(|(_, i)| i.facing);
                if !create_engine::nozzle::survives(clicked, behind) {
                    return Some(None);
                }
                props_on(
                    level,
                    state,
                    &[("facing", super::super::kinetics::dir_name(clicked))],
                )
            }
            _ => return None,
        };
        placed.map(Some)
    }
}

fn dir_of(face: BlockFace) -> Dir {
    match face {
        BlockFace::Down => Dir::Down,
        BlockFace::Up => Dir::Up,
        BlockFace::North => Dir::North,
        BlockFace::South => Dir::South,
        BlockFace::West => Dir::West,
        _ => Dir::East,
    }
}

/// The items of the blocks whose placement Create finishes after the template's.
struct Placed;

#[crate::platform::sunrise_part]
impl ItemPart for Placed {
    fn on_block_placed_by(&self, host: &mut dyn ServerHost, event: &mut OnBlockPlacedByEvent<'_>) {
        let Some(id) = states::id(event.state) else {
            return;
        };
        let Some((block, info)) = block_of(id) else {
            return;
        };
        let Some(dimension) = event.level.dimension().id(&*host).map(str::to_owned) else {
            return;
        };
        let Some(mut lv) = ServerLevel::new(host, &dimension) else {
            return;
        };
        let pos = event.pos;
        let clicked = dir_of(event.face);
        match block {
            Block::MetalGirder => girders::place(&mut lv, pos, clicked),
            Block::Placard | Block::Clipboard => {
                let placard = block == Block::Placard;
                let Some(f) = info.facing else {
                    return;
                };
                let face = prop(&*lv.host, event.state, "face").unwrap_or_default();
                let facing = decor::placed_facing(placard, &face, f);
                let written = flag(event.stack.components().is_some());
                let mut props = vec![("facing", super::super::kinetics::dir_name(facing))];
                if !placard {
                    props.push(("written", written));
                    let mut one = event.stack.clone();
                    let _ = one.set_count(1);
                    with(lv.dim, |d| d.clipboards.insert(pos, one));
                    persist::mark_pos_unsaved(lv.dim, pos);
                }
                if let Some(next) = with_props(&*lv.host, event.state, &props)
                    && next != event.state
                {
                    lv.put(pos, next);
                }
            }
            Block::PeculiarBell => with(lv.dim, |d| d.bell_checks.push(pos)),
            _ => {}
        }
    }
}

/// Resolve the destination before prediction or server placement touches
/// the world, so a failed click cannot consume a stack or clear a fluid.
struct LargeWheel;

#[crate::platform::sunrise_part]
impl ItemPart for LargeWheel {
    fn placement_context(
        &self,
        level: crate::platform::LevelSide<'_>,
        event: &mut PlacementContextEvent<'_>,
    ) -> Option<Option<PlacementContext>> {
        let (level, _) = states::level_view(level);
        let c = event.context;
        let pos = [c.pos.x, c.pos.y, c.pos.z];
        let (yaw, pitch, sneaking) = states::placement_view(c.source);
        let clicked_face = Dir::ALL[c.face as usize];
        let ctx = create_engine::place::Context {
            yaw,
            pitch,
            sneaking,
            clicked_face,
            operator: false,
        };
        let facts = level.block_states();
        let plan = create_engine::waterwheel::placement(
            pos,
            ctx,
            &create_engine::place::Neighbours(&|p| states::level_info_at(level, p)),
            |p| {
                level
                    .block_state(p)
                    .is_some_and(|s| facts.replaceable(s) == Some(true))
            },
        );
        if !plan.clear {
            return Some(None);
        }
        if plan.pos == pos {
            return None;
        }
        let mut next = c.clone();
        [next.pos.x, next.pos.y, next.pos.z] = plan.pos;
        next.hit_pos = next.pos;
        next.replace_clicked = true;
        next.inside = false;
        next.hit = [0, 1, 2]
            .map(|i| f64::from(plan.pos[i]) + 0.5 + 0.5 * f64::from(clicked_face.offset()[i]));
        Some(Some(next))
    }
}

/// FactoryPanelBlock and PlacardBlock.canAttachLenient: any collision behind the face.
struct LenientSupport;

#[crate::platform::sunrise_part]
impl crate::platform::BlockPart for LenientSupport {
    fn can_survive(
        &self,
        level: crate::platform::LevelSide<'_>,
        event: &mut crate::platform::CanSurviveEvent,
    ) -> Option<bool> {
        let (level, _) = states::level_view(level);
        let (_, info) = states::level_info(level, event.state)?;
        let offset = create_engine::factory::connected_direction(info.face?, info.facing?)
            .opposite()
            .offset();
        let pos = [event.pos.x, event.pos.y, event.pos.z];
        level
            .collision_shape([0, 1, 2].map(|i| pos[i] + offset[i]))
            .map(|boxes| !boxes.is_empty())
    }
}

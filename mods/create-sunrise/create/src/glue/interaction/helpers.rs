//! The placement helpers of blocks whose own `useItemOn` hands their item to Catnip: the piston
//! pole, gantry shaft and roller (`PoleHelper`s), the drill, saw and deployer (the free side
//! across their facing), a shaft on a steam engine and a large cog on a speed controller; CDG's
//! modular engine line (a `PoleHelper`), a shaft on a huge engine and the second pumpjack
//! bearing on a crank. Their
//! target is read from the level the same way on both sides: the client draws its ghost
//! (`placement.rs`) and answers the click as Create's client does, the server places
//! (`PlacementOffset.placeInWorld`). The deployer's click is its own (`processing::deployer`).

use super::super::server::ServerLevel;
use crate::glue::names::Named as _;
use crate::platform::{
    BlockFace, ClientHost, Flow, Host, HostBlockStates, InteractionResult, LevelRef, PlayerRef,
    RightClickBlockEvent, ServerHost,
};
use create_engine::Block;
use create_engine::kinetics::{Axis, Dir};
use create_engine::place;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    /// A `PoleHelper` on the axis of the block's facing (turned clockwise for the roller).
    Pole { clockwise: bool },
    /// The free side nearest the hit across the facing.
    Beside,
    /// `SteamEngineBlock.PlacementHelper`.
    SteamShaft,
    /// `SpeedControllerBlock.PlacementHelper`.
    SpeedCog,
    /// CDG's `HugeDieselEngineBlock.PlacementHelper`: the engine shaft two ahead.
    HugeShaft,
    /// CDG's `PumpjackCrankBlock.PlacementHelper`: the second bearing above the crank.
    CrankBearing,
}

/// A helper target's key naming the block it places when that is not the held item's (the
/// transform's whole new state): the huge engine's shaft, the crank's second bearing.
const BLOCK: &str = "@block";

/// The state a helper places for `item` with `props` (and its ghost): the block `BLOCK` names
/// or the item's, with the other properties set.
pub(super) fn helped_state(
    host: &dyn Host,
    item: crate::platform::ItemKey,
    props: &[(&str, String)],
) -> Option<crate::platform::BlockState> {
    let facts = host.block_states();
    let mut state = match props.iter().find(|(k, _)| *k == BLOCK) {
        Some((_, id)) => host.block_state_id(id)?,
        None => host.block_state_default(host.item_block(item)?)?,
    };
    for (k, v) in props.iter().filter(|(k, _)| *k != BLOCK) {
        state = state.with(&facts, k, v).unwrap_or(state);
    }
    Some(state)
}

/// What the helper of `item` does on `block`, the clicked state's properties its transform
/// copies, and how its block's `useItemOn` answers (`always`: `SUCCESS` even with no place, as
/// the drill and roller do).
struct Helper {
    kind: Kind,
    copies: &'static [&'static str],
    always: bool,
}

fn helper(item: &str, block: Block) -> Option<Helper> {
    let (kind, copies, always) = match (item, block) {
        ("create:piston_extension_pole", Block::PistonExtensionPole) => {
            (Kind::Pole { clockwise: false }, &["facing"][..], false)
        }
        // `.andThen(s -> s.setValue(POWERED, state.getValue(POWERED)))`.
        ("create:gantry_shaft", Block::GantryShaft) => (
            Kind::Pole { clockwise: false },
            &["facing", "powered"][..],
            false,
        ),
        ("create:mechanical_roller", Block::MechanicalRoller) => {
            (Kind::Pole { clockwise: true }, &["facing"][..], true)
        }
        ("create:mechanical_drill", Block::MechanicalDrill) => {
            (Kind::Beside, &["facing"][..], true)
        }
        ("create:mechanical_saw", Block::MechanicalSaw) => (
            Kind::Beside,
            &["facing", "axis_along_first", "flipped"][..],
            false,
        ),
        ("create:deployer", Block::Deployer) => {
            (Kind::Beside, &["facing", "axis_along_first"][..], false)
        }
        ("create:shaft", Block::SteamEngine) => (Kind::SteamShaft, &[][..], false),
        ("create:large_cogwheel", Block::RotationSpeedController) => {
            (Kind::SpeedCog, &[][..], false)
        }
        // CDG's `ModularDieselEngineBlock.useItemOn`: `SUCCESS` whenever the item matches.
        (
            "createdieselgenerators:large_diesel_engine",
            Block::CreatedieselgeneratorsLargeDieselEngine,
        ) => (Kind::Pole { clockwise: false }, &["facing"][..], true),
        ("create:shaft", Block::CreatedieselgeneratorsHugeDieselEngine) => {
            (Kind::HugeShaft, &[][..], false)
        }
        // The second bearing takes the crank's facing; `SUCCESS` whenever the item matches.
        ("createdieselgenerators:pumpjack_bearing", Block::CreatedieselgeneratorsPumpjackCrank) => {
            (Kind::CrankBearing, &["facing"][..], true)
        }
        _ => return None,
    };
    Some(Helper {
        kind,
        copies,
        always,
    })
}

/// Whether `item` only has helpers of this module (`matchesItem`): its ghost is never the
/// server's.
pub(super) fn own_item(item: &str) -> bool {
    matches!(
        item,
        "create:piston_extension_pole"
            | "create:gantry_shaft"
            | "create:mechanical_roller"
            | "create:mechanical_drill"
            | "create:mechanical_saw"
            | "create:deployer"
    )
}

/// The helper's `getOffset` for `item` clicked at `point` on the block at `pos` of `level`:
/// where it goes and the properties its transform sets on the item's block.
pub(crate) fn target(
    host: &dyn Host,
    level: LevelRef,
    player: PlayerRef,
    pos: [i32; 3],
    point: [f64; 3],
    item: &str,
) -> Option<super::HelperTarget> {
    let state = level.block_state(host, pos)?;
    let (block, info) = crate::glue::client_state(host, state)?;
    let h = helper(item, block)?;
    let facts = host.block_states();
    let free = |p: [i32; 3]| {
        level
            .block_state(host, p)
            .is_some_and(|s| facts.replaceable(s) == Some(true))
    };
    let hit = [0, 1, 2].map(|i| point[i] - f64::from(pos[i]) - 0.5);
    let axis_name = |a: Axis| super::super::transmission::axis_name(a).to_owned();
    let (at, mut props) = match h.kind {
        Kind::Pole { clockwise } => {
            let axis_of = |info: &create_engine::parts::StateInfo| {
                let f = info.facing?;
                Some(if clockwise { place::clockwise(f) } else { f }.axis())
            };
            let axis = axis_of(&info)?;
            let pole = |p| {
                level
                    .block_state(host, p)
                    .and_then(|s| crate::glue::client_state(host, s))
                    .is_some_and(|(b, i)| b == block && axis_of(&i) == Some(axis))
            };
            let range = super::assist_range(host, player);
            let at = place::pole_helper(pos, axis, hit, range, pole, free)?;
            (at, Vec::new())
        }
        Kind::Beside => (
            place::beside_helper(pos, info.facing?.axis(), hit, free)?,
            Vec::new(),
        ),
        Kind::SteamShaft => {
            let connected = create_engine::steam::connected_direction(info.face?, info.facing?);
            let [yaw, pitch] = player.entity().rotation(host)?;
            let looking = place::ordered_by_nearest(yaw, pitch);
            let (at, axis) = place::steam_shaft_helper(pos, connected, looking, free)?;
            (at, vec![("axis", axis_name(axis))])
        }
        Kind::SpeedCog => {
            let read = |p| crate::glue::client_state(host, level.block_state(host, p)?);
            let around = place::Neighbours(&read);
            let (at, axis) = place::speed_controller_helper(pos, info.axis?, free, |p, a| {
                around.valid_cog_position(p, true, a)
            })?;
            (at, vec![("axis", axis_name(axis))])
        }
        Kind::HugeShaft => {
            let [yaw, pitch] = player.entity().rotation(host)?;
            let looking = place::ordered_by_nearest(yaw, pitch);
            let (at, axis) = place::huge_engine_shaft_helper(pos, info.facing?, looking, free)?;
            let shaft = "createdieselgenerators:powered_engine_shaft".to_owned();
            (at, vec![(BLOCK, shaft), ("axis", axis_name(axis))])
        }
        Kind::CrankBearing => {
            // `crankSize.getValue() == 1`, from the crank's block entity on either side.
            let large = host
                .block_entity(level, pos)
                .and_then(|e| e.data(host))
                .is_some_and(|d| {
                    matches!(
                        crate::glue::kinetics::synced(
                            &d,
                            crate::glue::diesel::pumpjack::CRANK_LARGE
                        ),
                        Some(crate::platform::Tag::Byte(1))
                    )
                });
            // `getBlock() instanceof AirBlock`.
            let air = |p| {
                level
                    .block_state(host, p)
                    .and_then(|s| host.block_state_string(s))
                    .is_some_and(|t| {
                        matches!(
                            t.as_str(),
                            "minecraft:air" | "minecraft:cave_air" | "minecraft:void_air"
                        )
                    })
            };
            let at = place::crank_bearing_helper(pos, large, air)?;
            let bearing = "createdieselgenerators:pumpjack_bearing_b".to_owned();
            (at, vec![(BLOCK, bearing)])
        }
    };
    if !h.copies.is_empty() {
        let text = host.block_state_string(state)?;
        let (_, clicked) = super::super::states::split(&text);
        for key in h.copies {
            if let Some((_, v)) = clicked.iter().find(|(k, _)| k == key) {
                props.push((*key, (*v).to_owned()));
            }
        }
    }
    Some((at, props))
}

/// `useItemOn`'s guard for these helpers, the same on both sides: the held item's helper on
/// the clicked block, not sneaking (the game gives a sneaking player's click to the item
/// before the block anyway), by a player who may build.
fn clicked(
    host: &dyn Host,
    player: PlayerRef,
    level: LevelRef,
    event: &RightClickBlockEvent<'_>,
) -> Option<(Helper, String)> {
    let click = event.click;
    let item = click.stack?.item().name(host);
    if crate::glue::items::sneaking(host, player) || player.may_build(host) != Some(true) {
        return None;
    }
    let (block, _) = crate::glue::client_state(host, level.block_state(host, click.pos)?)?;
    // The deployer's click is `DeployerBlock.useItemOn`'s own.
    let h = helper(&item, block).filter(|_| block != Block::Deployer)?;
    Some((h, item))
}

/// The client's answer, as `placeInWorld` gives it there: `SUCCESS` for a target that can be
/// replaced (and always for the drill and roller), else the click goes on.
pub(super) fn right_click_client(
    host: &mut dyn ClientHost,
    event: &mut RightClickBlockEvent<'_>,
) -> Flow {
    let click = event.click;
    let (Some(player), Some(level)) = (host.player(click.player), host.level(host.dimension()))
    else {
        return Flow::Continue;
    };
    let Some((h, item)) = clicked(&*host, player, level, event) else {
        return Flow::Continue;
    };
    if crate::client_placement_banned(&item) {
        return Flow::Continue;
    }
    let found = target(&*host, level, player, click.pos, click.hit.point, &item).is_some();
    if !found && !h.always {
        return Flow::Continue;
    }
    *event.cancellation_result = InteractionResult::Success;
    Flow::Cancel
}

/// `PlacementOffset.placeInWorld` on the server: the item's block with the transform's
/// properties (waterlogged in a water source) at the target, its place sound, one used up
/// outside creative.
pub(super) fn right_click(host: &mut dyn ServerHost, event: &mut RightClickBlockEvent<'_>) -> Flow {
    let click = event.click;
    let Some(player) = host.player(click.player) else {
        return Flow::Continue;
    };
    let dimension = click.dimension.key().id().to_owned();
    let Some(mut lv) = ServerLevel::new(host, &dimension) else {
        return Flow::Continue;
    };
    let Some((h, item)) = clicked(&*lv.host, player, lv.level, event) else {
        return Flow::Continue;
    };
    if crate::server_placement_banned(&item) {
        return Flow::Continue;
    }
    let placed = place_target(&mut lv, player, click, &item, h.kind);
    if !placed && !h.always {
        return Flow::Continue;
    }
    *event.cancellation_result = InteractionResult::Success;
    Flow::Cancel
}

fn place_target(
    lv: &mut ServerLevel<'_>,
    player: PlayerRef,
    click: &crate::platform::BlockClick<'_>,
    item: &str,
    kind: Kind,
) -> bool {
    let level = lv.level;
    let Some((at, props)) = target(&*lv.host, level, player, click.pos, click.hit.point, item)
    else {
        return false;
    };
    let axis = props
        .iter()
        .find(|(k, _)| *k == "axis")
        .and_then(|(_, v)| match v.as_str() {
            "x" => Some(Axis::X),
            "y" => Some(Axis::Y),
            "z" => Some(Axis::Z),
            _ => None,
        });
    match (kind, axis) {
        // A shaft on an engine is the engine's powered shaft (`world.isClientSide ? SHAFT :
        // POWERED_SHAFT`), as the shaft helper's placement picks it.
        (Kind::SteamShaft, Some(axis)) => {
            return super::super::transmission::place_helped(
                lv,
                player,
                click,
                Block::Shaft,
                at,
                axis,
            ) == InteractionResult::Success;
        }
        (Kind::SpeedCog, Some(axis)) => {
            return super::super::transmission::place_helped(
                lv,
                player,
                click,
                Block::LargeCogwheel,
                at,
                axis,
            ) == InteractionResult::Success;
        }
        _ => {}
    }
    let Some(stack) = click.stack else {
        return false;
    };
    let host = &*lv.host;
    let facts = host.block_states();
    let Some(mut state) = helped_state(host, stack.item(), &props) else {
        return false;
    };
    let water = lv
        .block_state(at)
        .is_some_and(|s| super::super::server::is_water_source(host, s));
    state = state
        .with(&facts, "waterlogged", if water { "true" } else { "false" })
        .unwrap_or(state);
    let face = match Dir::ALL.into_iter().find(|d| {
        let o = d.offset();
        (0..3).all(|i| (at[i] - click.pos[i]).signum() == o[i])
    }) {
        Some(Dir::Down) => BlockFace::Down,
        Some(Dir::North) => BlockFace::North,
        Some(Dir::South) => BlockFace::South,
        Some(Dir::West) => BlockFace::West,
        Some(Dir::East) => BlockFace::East,
        _ => BlockFace::Up,
    };
    if player
        .place_block(&mut *lv.host, level, at, state, face, true)
        .is_err()
    {
        return false;
    }
    if !crate::glue::items::use_one(&mut *lv.host, player, click.hand) {
        return false;
    }
    lv.place_sound(at);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `getItemPredicate` and `getStatePredicate` of each helper: its own item on its own block,
    /// a shaft on an engine, a large cog on a controller; nothing else.
    #[test]
    fn each_helper_takes_its_item_on_its_block() {
        assert!(helper("create:gantry_shaft", Block::GantryShaft).is_some());
        assert!(helper("create:gantry_shaft", Block::PistonExtensionPole).is_none());
        assert!(helper("create:cogwheel", Block::RotationSpeedController).is_none());
        assert!(helper("create:large_cogwheel", Block::RotationSpeedController).is_some());
        assert!(helper("create:shaft", Block::SteamEngine).is_some());
        assert!(helper("create:shaft", Block::MechanicalDrill).is_none());
        let roller = helper("create:mechanical_roller", Block::MechanicalRoller).unwrap();
        assert_eq!(roller.kind, Kind::Pole { clockwise: true });
        assert!(roller.always);
        let saw = helper("create:mechanical_saw", Block::MechanicalSaw).unwrap();
        assert_eq!(saw.copies, ["facing", "axis_along_first", "flipped"]);
        assert!(!saw.always);
        for item in [
            "create:piston_extension_pole",
            "create:gantry_shaft",
            "create:mechanical_roller",
            "create:mechanical_drill",
            "create:mechanical_saw",
            "create:deployer",
        ] {
            assert!(own_item(item), "{item}");
        }
        assert!(!own_item("create:shaft"));
    }

    /// CDG's helpers: the modular engine on itself (a pole along its facing, `SUCCESS` always),
    /// a shaft on the huge engine, the pumpjack bearing on the crank (`SUCCESS` always).
    #[test]
    fn cdg_helpers_take_their_items_on_their_blocks() {
        let modular = helper(
            "createdieselgenerators:large_diesel_engine",
            Block::CreatedieselgeneratorsLargeDieselEngine,
        )
        .unwrap();
        assert_eq!(modular.kind, Kind::Pole { clockwise: false });
        assert_eq!(modular.copies, ["facing"]);
        assert!(modular.always);
        let huge = helper(
            "create:shaft",
            Block::CreatedieselgeneratorsHugeDieselEngine,
        )
        .unwrap();
        assert_eq!(huge.kind, Kind::HugeShaft);
        assert!(!huge.always);
        let crank = helper(
            "createdieselgenerators:pumpjack_bearing",
            Block::CreatedieselgeneratorsPumpjackCrank,
        )
        .unwrap();
        assert_eq!(crank.kind, Kind::CrankBearing);
        assert_eq!(crank.copies, ["facing"]);
        assert!(crank.always);
        // Not on each other's blocks, nor the normal engine.
        assert!(
            helper(
                "createdieselgenerators:large_diesel_engine",
                Block::CreatedieselgeneratorsDieselEngine
            )
            .is_none()
        );
        assert!(helper("create:shaft", Block::CreatedieselgeneratorsDieselEngine).is_none());
        assert!(
            helper(
                "createdieselgenerators:pumpjack_bearing",
                Block::CreatedieselgeneratorsPumpjackBearing
            )
            .is_none()
        );
    }
}

//! What the client draws of a pumpjack besides its blocks' own models, after CDG's renderers:
//! the crank's shaft, counterweight and rod (`PumpjackCrankRenderer`), the main bearing's top
//! (`NoShaftBearingRenderer`), the moving head's rope and the well's pipe column.
//! The arm itself is a moving structure (`contraptions::draw`'s swing): the bearing's top turns
//! with it, and the rod of its crank reaches for its hinge where the arm has swung it.
//!
//! Everything here is drawn from what the client already has: the crank's shown speed and size
//! (the kinetic block entity's), the arm's swing and the blocks around. A crank under an
//! assembled arm turns by the arm's swing, which counts its angle as the server does; any other
//! crank's angle is the client's own, as in Java (`PumpjackCrankBlockEntity.tick` runs on both
//! sides): it gains `min(|rpm|, 64) / 10` degrees a tick on the client's animation clock, and
//! its rod hangs down (no bearing).

use crate::glue::kinetics;
use crate::platform::{
    BlockEntityDrawContext, BlockEntityPart, BlockPart, ClientHost, HostBlockStates as _,
    Identifier, ModelRef, Registrar,
};
use create_engine::Block;
use create_engine::client::{Draw, Model};
use create_engine::diesel::pumpjack::{self as rules, Below};
use create_engine::kinetics::{Axis, Dir};
use std::cell::RefCell;
use std::collections::HashMap;

/// The models drawn here, by [`Part`] order (`CDGPartialModels`).
const MODELS: [&str; 5] = [
    "createdieselgenerators:block/pumpjack_crank/small_counterweight",
    "createdieselgenerators:block/pumpjack_crank/small_rod",
    "createdieselgenerators:block/pumpjack_rope",
    "createdieselgenerators:block/pumpjack_crank/large_counterweight",
    "createdieselgenerators:block/pumpjack_crank/large_rod",
];

#[derive(Clone, Copy)]
enum Part {
    Counterweight = 0,
    Rod = 1,
    Rope = 2,
    LargeCounterweight = 3,
    LargeRod = 4,
}

/// The crank's radius, blocks (`PumpjackCrankRenderer`): the small one's and the large one's.
const RADIUS: f64 = 0.8125;
const LARGE_RADIUS: f64 = 1.125;
/// How deep the rope's column is looked for under a well, at most.
const MAX_DEPTH: i32 = 4096;
/// Cranks remembered at most before [`CRANKS`] starts again.
const CRANKS_HELD: usize = 4096;

thread_local! {
    /// [`MODELS`] resolved on the last bake; empty before it and after a reset.
    static RESOLVED: RefCell<Vec<Option<ModelRef>>> = const { RefCell::new(Vec::new()) };
    /// Each drawn crank's turn: degrees a tick and the phase that keeps its angle continuous
    /// through speed changes (`angle = time * rate + phase`).
    static CRANKS: RefCell<HashMap<[i32; 3], (f32, f64)>> = RefCell::new(HashMap::new());
}

/// The model files to bake as standalone models (`Subsystem::standalone_models`).
pub(crate) fn standalone_models(models: &mut Vec<String>) {
    models.extend(MODELS.iter().map(|m| (*m).to_owned()));
}

/// Resolves [`MODELS`] after the host baked them.
pub(crate) fn models_baked(host: &dyn ClientHost) {
    let resolved = MODELS
        .iter()
        .map(|file| {
            let id = Identifier::parse(file).ok()?;
            host.render_assets().model(&id).ok()
        })
        .collect();
    RESOLVED.with_borrow_mut(|r| *r = resolved);
}

/// The client left its world.
pub(crate) fn client_reset() {
    RESOLVED.with_borrow_mut(Vec::clear);
    CRANKS.with_borrow_mut(HashMap::clear);
}

/// The bearing can assemble or reappear after the crank, even while the shaft is stopped.
/// A kept crank would still show its disconnected, hanging rod.
pub(crate) fn animated(block: Block) -> bool {
    block == Block::CreatedieselgeneratorsPumpjackCrank
}

/// Attaches the drawing part to the kinetic block entity type.
pub(crate) fn register(r: &mut dyn Registrar) {
    let kind = r.block_entity_type_key(kinetics::TYPE);
    if let Err(e) = r.block_entity_part(&kind, PumpjackDraw) {
        crate::create_log!("[create] the pumpjack's drawing part was refused: {e:?}");
    }
}

struct PumpjackDraw;

#[crate::platform::sunrise_part]
impl BlockPart for PumpjackDraw {}

#[crate::platform::sunrise_part]
impl BlockEntityPart for PumpjackDraw {
    fn block_entity_render_bounding_box(
        &self,
        _host: &dyn ClientHost,
        event: &mut crate::platform::BlockEntityRenderBoundingBoxEvent<'_>,
    ) {
        if event.state.block()
            == crate::glue::states::key(Block::CreatedieselgeneratorsPumpjackCrank)
        {
            // Both the hanging rod and the raised large hinge extend beyond the casing.
            *event.bounds = [-2.0, -4.0, -2.0, 3.0, 7.0, 3.0];
        }
    }

    fn block_entity_submit(
        &self,
        host: &dyn ClientHost,
        event: &mut crate::platform::BlockEntitySubmitEvent<'_>,
    ) {
        let event = crate::glue::Submit::of(event);
        let Some((block, info)) = crate::glue::client_state(host, event.state) else {
            return;
        };
        match block {
            Block::CreatedieselgeneratorsPumpjackCrank => {
                if let Some(facing) = info.facing {
                    let nbt = event.entity.nbt();
                    let rpm = kinetics::speeds_of(nbt)[0];
                    let large = matches!(
                        kinetics::synced(nbt, super::pumpjack::CRANK_LARGE),
                        Some(crate::platform::Tag::Byte(1))
                    );
                    ensure_models(host);
                    draw_crank(event.draw, event.pos, facing, rpm, large);
                }
            }
            Block::CreatedieselgeneratorsPumpjackBearing => {
                if let Some(facing) = info.facing {
                    // `NoShaftBearingRenderer`: the top turns with the arm.
                    let now = event.draw.game_time() as f64 + f64::from(event.draw.partial());
                    let angle = crate::glue::contraptions::draw::swing_at(event.pos)
                        .map_or(0.0, |s| s.angle_at(now));
                    kinetics::draw_turning(
                        event.draw,
                        block,
                        &[],
                        &Draw {
                            slot: 0,
                            model: Model::BearingTopMetal(facing),
                            axis: facing.axis(),
                            rpm: 0.0,
                            phase: angle,
                        },
                        event.pos,
                    );
                }
            }
            Block::CreatedieselgeneratorsPumpjackHole => {
                if let Some(length) = column(host, event.pos) {
                    ensure_models(host);
                    event.draw.push();
                    event.draw.translate([0.5, 0.0, 0.5]);
                    draw_rope(event.draw, length as f32);
                    event.draw.pop();
                }
            }
            _ => {}
        }
    }
}

/// A world change can clear the handles without rebaking the resource pack.
fn ensure_models(host: &dyn ClientHost) {
    if RESOLVED.with_borrow(Vec::is_empty) {
        models_baked(host);
    }
}

fn model(part: Part) -> Option<ModelRef> {
    RESOLVED.with_borrow(|r| r.get(part as usize).copied().flatten())
}

fn axis_vector(axis: Axis) -> [f32; 3] {
    match axis {
        Axis::X => [1.0, 0.0, 0.0],
        Axis::Y => [0.0, 1.0, 0.0],
        Axis::Z => [0.0, 0.0, 1.0],
    }
}

const Y: [f32; 3] = [0.0, 1.0, 0.0];
const Z: [f32; 3] = [0.0, 0.0, 1.0];
const ORIGIN: [f32; 3] = [0.0; 3];

/// The crank at `pos`'s angle now, degrees: `rate` a tick from where it was, continuous when the
/// rate changes.
fn crank_angle(pos: [i32; 3], rate: f32, now: f64) -> f32 {
    CRANKS.with_borrow_mut(|m| {
        if m.len() >= CRANKS_HELD && !m.contains_key(&pos) {
            m.clear();
        }
        let e = m.entry(pos).or_insert((rate, 0.0));
        if e.0 != rate {
            let was = now * f64::from(e.0) + e.1;
            *e = (rate, was - now * f64::from(rate));
        }
        (now * f64::from(rate) + e.1).rem_euclid(360.0) as f32
    })
}

/// `PumpjackCrankRenderer.renderSafe`: its shaft (`ShaftRenderer`), the counterweight at the
/// crank's angle about the axis across the shaft, and the rod from the crank pin toward its
/// arm's hinge where the arm has swung it (straight down with no arm, as an unassembled crank).
fn draw_crank(
    draw: &mut dyn BlockEntityDrawContext,
    pos: [i32; 3],
    facing: Dir,
    rpm: f32,
    large: bool,
) {
    let axis = facing.axis();
    // The shaft turns as any shaft at the crank's speed.
    let phase = create_engine::client::rotation_offset(
        Block::CreatedieselgeneratorsPumpjackCrank,
        axis,
        pos,
    );
    kinetics::draw_turning(
        draw,
        Block::CreatedieselgeneratorsPumpjackCrank,
        &[],
        &Draw {
            slot: 0,
            model: Model::Shaft(axis),
            axis,
            rpm,
            phase,
        },
        pos,
    );

    let (weight, rod) = if large {
        (model(Part::LargeCounterweight), model(Part::LargeRod))
    } else {
        (model(Part::Counterweight), model(Part::Rod))
    };
    let now = draw.game_time() as f64 + f64::from(draw.partial());
    let arm = crate::glue::contraptions::draw::swing_for_crank(pos);
    let angle = match &arm {
        Some((_, _, swing)) => swing.crank_at(now),
        None => crank_angle(pos, rules::step(rpm), draw.animation_time()),
    };
    let x_axis = axis == Axis::X;
    let v = (f64::from(if x_axis { angle } else { -angle }) + 90.0).to_radians();
    let radius = if large { LARGE_RADIUS } else { RADIUS };
    let (sin, cos) = (v.sin() * radius, v.cos() * radius);
    // From the pin to where the rod goes, in the crank's plane: its arm's hinge's centre where
    // the arm has swung it, or far below.
    let (dst_y, dst_across) = match &arm {
        Some((bearing, bearing_axis, swing)) => {
            let hinge = hinge_centre(*bearing, *bearing_axis, swing, now);
            let across = if x_axis { 0 } else { 2 };
            (
                hinge[1] - f64::from(pos[1]) - sin - 1.25,
                hinge[across] - f64::from(pos[across]) - cos - 0.5,
            )
        }
        None => (-1000.0 - sin - 1.25 - f64::from(pos[1]), -cos - 0.5),
    };
    let (sin, cos) = (sin as f32, cos as f32);

    draw.push();
    if x_axis {
        draw.translate([0.5, 1.25, 0.0]);
        draw.rotate_about(Z, angle, ORIGIN);
    } else {
        draw.translate([0.0, 1.25, 0.5]);
        draw.rotate_about(Y, 90.0, ORIGIN);
        draw.rotate_about(Z, angle, ORIGIN);
    }
    if let Some(weight) = weight {
        let _ = draw.model(weight, 0xFFFF_FFFF);
    }
    draw.pop();

    draw.push();
    if x_axis {
        let turn = dst_y.atan2(dst_across).to_degrees() as f32 - 90.0;
        draw.translate([0.5, 1.25, 0.0]);
        draw.translate([cos, sin, 0.0]);
        draw.rotate_about(Z, turn, ORIGIN);
    } else {
        let turn = dst_across.atan2(dst_y).to_degrees() as f32;
        draw.translate([0.0, 1.25, 0.5]);
        draw.translate([0.0, sin, cos]);
        draw.rotate_about(Y, 90.0, ORIGIN);
        draw.rotate_about(Z, turn, ORIGIN);
    }
    if let Some(rod) = rod {
        let _ = draw.model(rod, 0xFFFF_FFFF);
    }
    draw.pop();
}

/// Where the hinge of the arm swinging on `bearing` is at `now`: its block's centre turned with
/// the arm about the bearing's centre, as the arm's blocks are drawn.
fn hinge_centre(bearing: [i32; 3], axis: Axis, swing: &rules::Swing, now: f64) -> [f64; 3] {
    let v = create_engine::actors::turn_vec(
        swing.hinge.map(f64::from),
        axis,
        f64::from(swing.angle_at(now)),
    );
    [0, 1, 2].map(|i| f64::from(bearing[i]) + 0.5 + v[i])
}

/// `PumpjackHeadMovementBehaviour.renderInContraption`: the head moves, the bottom of the
/// rope stays 0.8 blocks above the well's base. Both points are local to the bearing.
fn rope_pose(head: [i32; 3], well_y: i32, axis: Axis, angle: f32) -> ([f32; 3], f32, f32) {
    let rest = head.map(|v| v as f32 + 0.5);
    let top = create_engine::actors::turn_vec(head.map(f64::from), axis, f64::from(angle))
        .map(|v| v as f32 + 0.5);
    let down = top[1] - (well_y as f32 + 0.8);
    let across = match axis {
        Axis::X => top[2] - rest[2],
        Axis::Z => rest[0] - top[0],
        Axis::Y => 0.0,
    };
    (top, across.atan2(down).to_degrees(), down.hypot(across))
}

pub(crate) fn draw_head_rope(
    host: &dyn ClientHost,
    draw: &mut dyn BlockEntityDrawContext,
    head: [i32; 3],
    well_y: i32,
    axis: Axis,
    angle: f32,
) {
    ensure_models(host);
    let (top, tilt, length) = rope_pose(head, well_y, axis, angle);
    draw.push();
    draw.translate(top);
    draw.rotate_about(axis_vector(axis), tilt, ORIGIN);
    draw_rope(draw, length);
    draw.pop();
}

fn draw_rope(draw: &mut dyn BlockEntityDrawContext, length: f32) {
    let Some(rope) = model(Part::Rope) else {
        return;
    };
    draw.scale([1.0, length, 1.0]);
    let _ = draw.model(rope, 0xFFFF_FFFF);
}

/// The well at `pos`'s pipe column as the client sees it (`PumpjackHoleBlockEntity.tick`, which
/// runs on both sides): its length down to bedrock, None when it breaks first.
fn column(host: &dyn ClientHost, pos: [i32; 3]) -> Option<u32> {
    let level = host.level(host.dimension())?;
    let meta = host.block_states();
    rules::column(MAX_DEPTH, |i| {
        let p = [pos[0], pos[1] - i - 1, pos[2]];
        let Some(state) = level.block_state(host, p) else {
            return Below::Other;
        };
        let open = |side: &str| state.property(&meta, side).ok().flatten() == Some("true");
        match crate::glue::client_state(host, state) {
            Some((Block::FluidPipe | Block::EncasedFluidPipe, _)) => Below::Pipe {
                through: open("up") && open("down"),
            },
            Some((Block::GlassFluidPipe, info)) => Below::Glass {
                vertical: info.axis == Some(Axis::Y),
            },
            // `#pumpjack_pipe` and `#oil_deposit` as the mod's tags fill them.
            _ => match host.block_state_string(state).as_deref().map(block_name) {
                Some("tfmg:industrial_pipe") => Below::Tagged,
                Some("minecraft:bedrock") => Below::Deposit,
                _ => Below::Other,
            },
        }
    })
}

/// A block state string's block (`minecraft:bedrock` of `minecraft:bedrock[...]`).
fn block_name(state: &str) -> &str {
    state.split('[').next().unwrap_or(state)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rope_lands_on_the_well_through_the_whole_swing() {
        for (axis, head) in [(Axis::X, [-1, 0, 8]), (Axis::Z, [-8, 2, 1])] {
            for angle in [-24.0, -6.5, 0.0, 10.0, 23.0] {
                let (top, tilt, length) = rope_pose(head, -7, axis, angle);
                let tip = create_engine::actors::turn_vec(
                    [0.0, -f64::from(length), 0.0],
                    axis,
                    f64::from(tilt),
                );
                let target = [head[0] as f32 + 0.5, -6.2, head[2] as f32 + 0.5];
                for i in 0..3 {
                    assert!((top[i] + tip[i] as f32 - target[i]).abs() < 1e-5);
                }
            }
        }
    }

    #[test]
    fn a_crank_keeps_its_angle_through_a_speed_change() {
        let pos = [1, 2, 3];
        CRANKS.with_borrow_mut(HashMap::clear);
        assert_eq!(crank_angle(pos, 6.4, 0.0), 0.0);
        let at = crank_angle(pos, 6.4, 10.0);
        assert!((at - 64.0).abs() < 1e-3);
        // Slower from tick 10: still 64 there, then on at the new rate.
        assert!((crank_angle(pos, 0.8, 10.0) - 64.0).abs() < 1e-3);
        assert!((crank_angle(pos, 0.8, 20.0) - 72.0).abs() < 1e-3);
        // Stopped at tick 20: it stays there.
        assert!((crank_angle(pos, 0.0, 20.0) - 72.0).abs() < 1e-3);
        assert!((crank_angle(pos, 0.0, 100.0) - 72.0).abs() < 1e-3);
    }

    #[test]
    fn a_state_string_names_its_block() {
        assert_eq!(block_name("minecraft:bedrock"), "minecraft:bedrock");
        assert_eq!(
            block_name("create:fluid_pipe[up=true]"),
            "create:fluid_pipe"
        );
    }
}
